// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The sidebar: the library's views, devices, people, albums and tags.
//! Photos, Events, Map, Favourites, On this day, Recently imported, No date,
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
//! tag: the window imports them into it. A smart album takes none. From
//! the "Albums" heading down, they are meant for an album or a tag: the
//! window refuses them anywhere else there ([`Sidebar::among_albums_and_tags`]),
//! so that a drop that just misses a row does not import them without it.
//!
//! Albums and tags are put in folders by dragging their rows: on another
//! of its kind for a new folder holding both, on a folder to go in it, on
//! its section's heading to go back to the top. The window does the moves
//! ([`Sidebar::connect_moved`]). An album folder is a row of its own, which
//! leads nowhere; a tag folder is a tag with tags under it. Folders are
//! always open, as the tag tree is. A new folder is named in its row
//! ([`Sidebar::name_folder`]): a field in place of its name.
//! The same moves are in the menu of an album or a tag (a secondary click,
//! or Menu or Shift+F10 on the row with the focus): into a folder of its
//! kind, or back to the top. Its menu also deletes it, as Delete does on
//! the row with the focus ([`Sidebar::focused`]). An album folder's menu
//! renames it, or ungroups it: its albums go back to the top
//! ([`Sidebar::connect_chosen`]).

use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    rc::Rc,
};

use gtk::{gdk, gio, glib, prelude::*};

use crate::{
    device_source::{Device, DeviceId, DeviceKind},
    shortcuts::{self, Scope},
    source::{Album, AlbumId, Tag, TagId},
};

/// The sidebar's width.
pub const SIDEBAR_WIDTH: i32 = 210;

/// How far a tag is indented under the one it sits in, and an album under
/// its folder.
const TAG_INDENT: i32 = 14;

/// The album whose row is dragged within the sidebar.
#[derive(Clone, Copy, glib::Boxed)]
#[boxed_type(name = "GlisterDraggedAlbum")]
struct DraggedAlbum(AlbumId);

/// The tag whose row is dragged within the sidebar.
#[derive(Clone, Copy, glib::Boxed)]
#[boxed_type(name = "GlisterDraggedTag")]
struct DraggedTag(TagId);

/// Where an album or a tag dragged within the sidebar is dropped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DropPlace {
    /// On the row of an album or a tag.
    Row(Destination),
    /// On the row of an album folder.
    AlbumFolder(String),
    /// On its section's heading, or on "New album": the top.
    Top,
}

/// What a row's menu asks for, but a move ([`Sidebar::connect_moved`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RowChoice {
    /// Delete the album or the tag.
    Delete(Destination),
    /// Rename the albums' folder of this name, in its row.
    Rename(String),
    /// Put the albums of the folder of this name back at the top.
    Ungroup(String),
}

impl RowChoice {
    /// Its entry in the menu, and the name of the entry's action.
    fn entry(&self) -> (&'static str, &'static str) {
        match self {
            RowChoice::Delete(_) => ("Delete…", "delete"),
            RowChoice::Rename(_) => ("Rename…", "rename"),
            RowChoice::Ungroup(_) => ("Ungroup", "ungroup"),
        }
    }
}

/// A folder of the sidebar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Folder {
    /// The albums' folder of this name.
    Albums(String),
    /// A tag with tags under it.
    Tag(TagId),
}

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

/// Told the album or the tag dragged within the sidebar, and where it was
/// dropped.
type Moved = Box<dyn Fn(Destination, DropPlace)>;

/// Told what a row's menu asks for.
type Chosen = Box<dyn Fn(RowChoice)>;

/// The rows that lead somewhere.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Destination {
    Photos,
    /// Every event, and each event's photos.
    Events,
    /// Where the pictures were taken.
    Map,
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
    map: Row,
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
    /// Told the album or the tag dragged, and where it was dropped.
    moved: Rc<RefCell<Option<Moved>>>,
    /// Told what a row's menu asks for.
    chosen: Rc<RefCell<Option<Chosen>>>,
    /// One row per album, by name, above "New album": each folder's after
    /// the folder's own row.
    albums: Rc<RefCell<Vec<(AlbumId, gtk::ListBoxRow)>>>,
    /// One row per album folder, by name.
    album_folders: Rc<RefCell<Vec<(String, gtk::ListBoxRow)>>>,
    /// The albums and the tags listed, as given: what their menus offer.
    listed: Rc<RefCell<Listed>>,
    /// "Albums": the albums and the tags come after it.
    albums_heading: gtk::ListBoxRow,
    new_album: Row,
    /// One row per tag, as a tree, at the end.
    tags: Rc<RefCell<Vec<(TagId, gtk::ListBoxRow)>>>,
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
        let map = row(&list, "mark-location-symbolic", "Map", true);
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
        let albums_heading = heading(&list, "Albums", None);
        let new_album = row(&list, "list-add-symbolic", "New album", true);
        let tags_heading = heading(&list, "Tags", None);
        let no_tags = row(&list, "user-bookmarks-symbolic", "No tags yet", false).row;
        list.select_row(Some(&photos.row));

        let widget = gtk::ScrolledWindow::new();
        widget.add_css_class("sidebar");
        widget.set_hscrollbar_policy(gtk::PolicyType::Never);
        widget.set_size_request(SIDEBAR_WIDTH, -1);
        widget.set_child(Some(&list));
        let sidebar = Self {
            widget,
            list,
            photos,
            events,
            map,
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
            moved: Rc::default(),
            chosen: Rc::default(),
            albums: Rc::default(),
            album_folders: Rc::default(),
            listed: Rc::default(),
            albums_heading,
            new_album,
            tags: Rc::default(),
            no_tags,
            people_heading,
            people,
        };
        // Dropped there, an album or a tag leaves its folder.
        let album = DraggedAlbum::static_type();
        sidebar.take_drops(&sidebar.albums_heading, None, album, DropPlace::Top);
        sidebar.take_drops(&sidebar.new_album.row, None, album, DropPlace::Top);
        let tag = DraggedTag::static_type();
        sidebar.take_drops(&tags_heading, None, tag, DropPlace::Top);
        sidebar.drags_rows();
        sidebar.offers_menus();
        sidebar
    }

    /// Lists `albums`, in their order, in place of those listed: each
    /// folder's albums come together, and show indented under a row for
    /// the folder. The window then marks where it is again
    /// ([`Self::select`]).
    pub fn set_albums(&self, albums: &[Album]) {
        for (_, row) in self.albums.take() {
            self.remove(&row);
        }
        for (_, row) in self.album_folders.take() {
            self.remove(&row);
        }
        let mut rows = Vec::with_capacity(albums.len());
        let mut folders = Vec::new();
        let mut folder: Option<&String> = None;
        for album in albums {
            if album.folder.as_ref() != folder {
                folder = album.folder.as_ref();
                if let Some(folder) = folder {
                    // The folder leads nowhere: it only holds its albums.
                    let row = new_row("folder-symbolic", folder, true).row;
                    row.add_css_class("sidebar-folder");
                    row.set_activatable(false);
                    row.set_selectable(false);
                    self.take_drops(
                        &row,
                        None,
                        DraggedAlbum::static_type(),
                        DropPlace::AlbumFolder(folder.clone()),
                    );
                    self.list.insert(&row, self.new_album.row.index());
                    folders.push((folder.clone(), row));
                }
            }
            let icon = if album.query.is_some() {
                "folder-saved-search-symbolic"
            } else {
                "folder-pictures-symbolic"
            };
            let row = new_row(icon, &album.name, true).row;
            if let (Some(_), Some(content)) = (folder, row.child()) {
                content.set_margin_start(TAG_INDENT);
            }
            let destination = Destination::Album(album.id);
            // A smart album takes nothing by hand.
            self.take_drops(
                &row,
                album.query.is_none().then_some(destination),
                DraggedAlbum::static_type(),
                DropPlace::Row(destination),
            );
            self.list.insert(&row, self.new_album.row.index());
            rows.push((album.id, row));
        }
        self.albums.replace(rows);
        self.album_folders.replace(folders);
        self.listed.borrow_mut().albums = albums.to_vec();
    }

    /// Takes `row` out of the list, without the menu it may hold.
    fn remove(&self, row: &gtk::ListBoxRow) {
        let mut child = row.first_child();
        while let Some(current) = child {
            child = current.next_sibling();
            if current.is::<gtk::Popover>() {
                current.unparent();
            }
        }
        self.list.remove(row);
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

    /// Lets `row` take what is dropped on it. Files dragged from another
    /// application, if it leads to `files`, an album or a tag: a drag that
    /// started in Glister holds library originals or copies of them, and
    /// is refused, as on the window. And the rows of the sidebar dragged
    /// as `dragged` (an album's, or a tag's), dropped at `place`: these
    /// move, which is why the target takes both actions.
    fn take_drops(
        &self,
        row: &gtk::ListBoxRow,
        files: Option<Destination>,
        dragged: glib::Type,
        place: DropPlace,
    ) {
        let file_list = gdk::FileList::static_type();
        let target = gtk::DropTarget::new(
            glib::Type::INVALID,
            gdk::DragAction::COPY | gdk::DragAction::MOVE,
        );
        target.set_types(&[file_list, dragged]);
        target.connect_accept(move |_, drop| {
            let formats = drop.formats();
            // Files are only ever copied: a drag that offers nothing but to
            // move them would have its application delete them once dropped.
            formats.contains_type(dragged)
                || (files.is_some()
                    && drop.drag().is_none()
                    && drop.actions().contains(gdk::DragAction::COPY)
                    && formats.contains_type(file_list))
        });
        let (dropped, moved) = (Rc::clone(&self.dropped), Rc::clone(&self.moved));
        target.connect_drop(move |_, value, _, _| {
            if let Ok(list) = value.get::<gdk::FileList>() {
                return match (dropped.borrow().as_ref(), files) {
                    (Some(dropped), Some(destination)) => {
                        dropped(destination, &list);
                        true
                    }
                    _ => false,
                };
            }
            let dragged = if let Ok(album) = value.get::<DraggedAlbum>() {
                Destination::Album(album.0)
            } else if let Ok(tag) = value.get::<DraggedTag>() {
                Destination::Tag(tag.0)
            } else {
                return false;
            };
            // Dropped on itself, it stays.
            if place == DropPlace::Row(dragged) {
                return false;
            }
            match moved.borrow().as_ref() {
                Some(moved) => {
                    moved(dragged, place.clone());
                    true
                }
                None => false,
            }
        });
        row.add_controller(target);
    }

    /// Whether the point (`x`, `y`) of `widget` is in the sidebar, among
    /// the albums and the tags: at the "Albums" heading or below. Files
    /// held there go to the album or the tag whose row they are over, and
    /// nowhere otherwise: a heading, a folder, a smart album, the space
    /// between two rows. Not under the header, which covers the rows
    /// scrolled there.
    pub fn among_albums_and_tags(&self, widget: &impl IsA<gtk::Widget>, x: f64, y: f64) -> bool {
        let point = gtk::graphene::Point::new(x as f32, y as f32);
        let under_header = self.list.margin_top() as f32;
        let below_header = widget
            .compute_point(&self.widget, &point)
            .is_some_and(|point| point.y() >= under_header);
        below_header
            && self.holds(widget, x, y)
            && widget
                .compute_point(&self.albums_heading, &point)
                .is_some_and(|point| point.y() >= 0.0)
    }

    /// Whether the point (`x`, `y`) of `widget` is in the sidebar, shown.
    pub fn holds(&self, widget: &impl IsA<gtk::Widget>, x: f64, y: f64) -> bool {
        let point = gtk::graphene::Point::new(x as f32, y as f32);
        self.widget.is_mapped()
            && widget
                .compute_point(&self.widget, &point)
                .is_some_and(|point| self.widget.contains(point.x().into(), point.y().into()))
    }

    /// What tells the album or the tag a row is the row of, if it is one
    /// of theirs.
    fn album_or_tag(&self) -> impl Fn(&gtk::ListBoxRow) -> Option<Destination> + 'static {
        let (albums, tags) = (Rc::clone(&self.albums), Rc::clone(&self.tags));
        move |row| {
            let albums = albums.borrow();
            let album = albums.iter().find(|(_, known)| known == row);
            let tags = tags.borrow();
            let tag = tags.iter().find(|(_, known)| known == row);
            let album = album.map(|(id, _)| Destination::Album(*id));
            album.or(tag.map(|(id, _)| Destination::Tag(*id)))
        }
    }

    /// Lets the rows of the albums and the tags be dragged within the
    /// sidebar: one controller on the list, for whichever row is under the
    /// pointer.
    fn drags_rows(&self) {
        let source = gtk::DragSource::new();
        source.set_actions(gdk::DragAction::MOVE);
        let (list, leads_to) = (self.list.downgrade(), self.album_or_tag());
        source.connect_prepare(move |source, _, y| {
            let row = list.upgrade()?.row_at_y(y as i32)?;
            let dragged = match leads_to(&row)? {
                Destination::Album(album) => DraggedAlbum(album).to_value(),
                Destination::Tag(tag) => DraggedTag(tag).to_value(),
                _ => return None,
            };
            // The row itself follows the pointer.
            source.set_icon(Some(&gtk::WidgetPaintable::new(Some(&row))), 0, 0);
            Some(gdk::ContentProvider::for_value(&dragged))
        });
        self.list.add_controller(source);
    }

    /// The menu of an album, a tag or an album folder opens on a secondary
    /// click on its row, where the click was, or on Menu or Shift+F10 on
    /// the row with the focus, under it: one controller of each on the
    /// list.
    fn offers_menus(&self) {
        let menus = RowMenus {
            albums: Rc::clone(&self.albums),
            album_folders: Rc::clone(&self.album_folders),
            tags: Rc::clone(&self.tags),
            listed: Rc::clone(&self.listed),
            moved: Rc::clone(&self.moved),
            chosen: Rc::clone(&self.chosen),
        };
        let click = gtk::GestureClick::new();
        click.set_button(gdk::BUTTON_SECONDARY);
        let (list, clicked) = (self.list.downgrade(), menus.clone());
        click.connect_pressed(move |gesture, _, x, y| {
            let Some(list) = list.upgrade() else {
                return;
            };
            let Some(row) = list.row_at_y(y as i32) else {
                return;
            };
            // Where the click was, in the row.
            let point = list
                .compute_point(&row, &gtk::graphene::Point::new(x as f32, y as f32))
                .unwrap_or_default();
            let at = gdk::Rectangle::new(point.x() as i32, point.y() as i32, 1, 1);
            if clicked.open(&row, Some(at)) {
                gesture.set_state(gtk::EventSequenceState::Claimed);
            }
        });
        self.list.add_controller(click);
        let list = self.list.downgrade();
        let keys = shortcuts::controller(Scope::Menu, move |_| {
            let row = list.upgrade().and_then(|list| {
                let row = list.root()?.focus().and_downcast::<gtk::ListBoxRow>()?;
                (row.parent()? == list).then_some(row)
            });
            row.is_some_and(|row| menus.open(&row, None))
        });
        self.list.add_controller(keys);
    }

    /// `dropped` is told the album or the tag files from another
    /// application were dropped on, and the files.
    pub fn connect_files_dropped(&self, dropped: impl Fn(Destination, &gdk::FileList) + 'static) {
        self.dropped.replace(Some(Box::new(dropped)));
    }

    /// `moved` is told the album or the tag whose row was dragged, and
    /// where it was dropped: never on itself.
    pub fn connect_moved(&self, moved: impl Fn(Destination, DropPlace) + 'static) {
        self.moved.replace(Some(Box::new(moved)));
    }

    /// `chosen` is told what a row's menu asks for, once the menu is
    /// closed. A move it asks for goes to [`Self::connect_moved`]'s, as
    /// if the row had been dropped there.
    pub fn connect_chosen(&self, chosen: impl Fn(RowChoice) + 'static) {
        self.chosen.replace(Some(Box::new(chosen)));
    }

    /// The album or the tag whose row has the keyboard focus, if one has.
    pub fn focused(&self) -> Option<Destination> {
        let row = self
            .list
            .root()?
            .focus()
            .and_downcast::<gtk::ListBoxRow>()?;
        self.album_or_tag()(&row)
    }

    /// Whether the row of an album folder has the keyboard focus.
    pub fn folder_focused(&self) -> bool {
        let focus = self.list.root().and_then(|root| root.focus());
        let Some(row) = focus.and_downcast::<gtk::ListBoxRow>() else {
            return false;
        };
        self.album_folders
            .borrow()
            .iter()
            .any(|(_, known)| *known == row)
    }

    /// Edits the name of `folder` in its row: a field in place of the
    /// name, with the focus, its text selected. Enter, or the focus going
    /// elsewhere, gives `named` the name typed, trimmed, unless it is
    /// empty or the folder's own; Esc gives it nothing.
    pub fn name_folder(&self, folder: &Folder, named: impl Fn(String) + 'static) {
        let row = match folder {
            Folder::Albums(name) => self
                .album_folders
                .borrow()
                .iter()
                .find(|(known, _)| known == name)
                .map(|(_, row)| row.clone()),
            Folder::Tag(tag) => self.tag_row(*tag),
        };
        let Some(content) = row.and_then(|row| row.child()).and_downcast::<gtk::Box>() else {
            return;
        };
        let Some(label) = content
            .first_child()
            .and_then(|icon| icon.next_sibling())
            .and_downcast::<gtk::Label>()
        else {
            return;
        };
        let old = label.label().to_string();
        let entry = gtk::Entry::new();
        entry.add_css_class("sidebar-name");
        entry.set_text(&old);
        entry.set_hexpand(true);
        entry.set_width_chars(1);
        entry.update_property(&[gtk::accessible::Property::Label("Folder name")]);
        label.set_visible(false);
        content.insert_child_after(&entry, Some(&label));

        // What had the focus takes it back from the field: taken out with
        // it, the field would have GTK give it to the next row, which the
        // list would then mark as where the window is.
        let before = self
            .list
            .root()
            .and_then(|root| root.focus())
            .map(|widget| widget.downgrade());
        // Once: taking the focus from the field is leaving it.
        let done = Cell::new(false);
        let finish = Rc::new(move |entry: &gtk::Entry, keep: bool| {
            if done.replace(true) {
                return;
            }
            let name = entry.text().trim().to_owned();
            if let Some(root) = entry.root()
                && root.focus().is_some_and(|focus| focus.is_ancestor(entry))
            {
                match before.as_ref().and_then(|widget| widget.upgrade()) {
                    Some(widget) if widget.root().is_some() => {
                        widget.grab_focus();
                    }
                    _ => root.set_focus(gtk::Widget::NONE),
                }
            }
            label.set_visible(true);
            content.remove(entry);
            if keep && !name.is_empty() && name != old {
                named(name);
            }
        });
        let finished = Rc::clone(&finish);
        entry.connect_activate(move |entry| finished(entry, true));
        let keys = gtk::EventControllerKey::new();
        let (finished, field) = (Rc::clone(&finish), entry.downgrade());
        keys.connect_key_pressed(move |_, key, _, _| {
            if key != gdk::Key::Escape {
                return glib::Propagation::Proceed;
            }
            if let Some(field) = field.upgrade() {
                finished(&field, false);
            }
            glib::Propagation::Stop
        });
        entry.add_controller(keys);
        let focus = gtk::EventControllerFocus::new();
        let (finished, field) = (Rc::clone(&finish), entry.downgrade());
        focus.connect_leave(move |_| {
            // Once GTK is done moving the focus: the field leaves its row.
            let (finished, field) = (Rc::clone(&finished), field.clone());
            glib::idle_add_local_once(move || {
                if let Some(field) = field.upgrade() {
                    finished(&field, true);
                }
            });
        });
        entry.add_controller(focus);
        // A field that cannot take the focus would never lose it.
        if !entry.grab_focus() {
            finish(&entry, false);
        }
    }

    /// `ejected` is told the device whose eject button is clicked.
    pub fn connect_eject(&self, ejected: impl Fn(DeviceId) + 'static) {
        self.eject.replace(Some(Box::new(ejected)));
    }

    /// Lists `tags`, a tree with each after its parent, in place of those
    /// listed: each indented under its parent, with how many items have
    /// it. A tag with tags under it and no item shows as a folder. The
    /// window then marks where it is again ([`Self::select`]).
    pub fn set_tags(&self, tags: &[Tag]) {
        for (_, row) in self.tags.take() {
            self.remove(&row);
        }
        let parents: HashSet<TagId> = tags.iter().filter_map(|tag| tag.parent).collect();
        let mut depths: HashMap<TagId, i32> = HashMap::new();
        let mut rows = Vec::with_capacity(tags.len());
        for tag in tags {
            let depth = tag
                .parent
                .and_then(|parent| depths.get(&parent))
                .map_or(0, |depth| depth + 1);
            depths.insert(tag.id, depth);
            let icon = if tag.count == 0 && parents.contains(&tag.id) {
                "folder-symbolic"
            } else {
                "user-bookmarks-symbolic"
            };
            let row = new_row(icon, &tag.name, true);
            row.row.add_css_class("sidebar-tag");
            if let Some(content) = row.row.child() {
                content.set_margin_start(depth * TAG_INDENT);
            }
            if tag.count > 0 {
                row.count.set_label(&thousands(tag.count as usize));
            }
            let destination = Destination::Tag(tag.id);
            self.take_drops(
                &row.row,
                Some(destination),
                DraggedTag::static_type(),
                DropPlace::Row(destination),
            );
            self.list.append(&row.row);
            rows.push((tag.id, row.row));
        }
        self.no_tags.set_visible(tags.is_empty());
        self.tags.replace(rows);
        self.listed.borrow_mut().tags = tags.to_vec();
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
            } else if *row == sidebar.map.row {
                Destination::Map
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
            Some(Destination::Map) => Some(self.map.row.clone()),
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

/// The albums and the tags the sidebar lists.
#[derive(Default)]
struct Listed {
    albums: Vec<Album>,
    tags: Vec<Tag>,
}

/// What the rows' menus are made from, and whom they tell.
#[derive(Clone)]
struct RowMenus {
    albums: Rc<RefCell<Vec<(AlbumId, gtk::ListBoxRow)>>>,
    album_folders: Rc<RefCell<Vec<(String, gtk::ListBoxRow)>>>,
    tags: Rc<RefCell<Vec<(TagId, gtk::ListBoxRow)>>>,
    listed: Rc<RefCell<Listed>>,
    moved: Rc<RefCell<Option<Moved>>>,
    chosen: Rc<RefCell<Option<Chosen>>>,
}

/// What a row's menu holds.
struct Entries {
    /// The album or the tag it moves, if it moves one: into one of
    /// `folders` ("Move to folder"), each with its name, or to the top if
    /// `top` ("Move to the top").
    moved: Option<Destination>,
    folders: Vec<(String, DropPlace)>,
    top: bool,
    /// What the other entries ask for.
    choices: Vec<RowChoice>,
}

impl RowMenus {
    /// Opens the menu of `row`, pointing `at` that place in it, else at
    /// the row: whether it has one.
    fn open(&self, row: &gtk::ListBoxRow, at: Option<gdk::Rectangle>) -> bool {
        let Some(entries) = self.entries(row) else {
            return false;
        };
        let menu = gio::Menu::new();
        let actions = gio::SimpleActionGroup::new();
        let moves = gio::Menu::new();
        if let Some(moved) = entries.moved
            && !entries.folders.is_empty()
        {
            let folders = gio::Menu::new();
            for (index, (name, _)) in entries.folders.iter().enumerate() {
                // An underscore is a menu's mnemonic: doubled, it shows.
                let entry = gio::MenuItem::new(Some(&name.replace('_', "__")), None);
                entry.set_action_and_target_value(
                    Some("row.move-into"),
                    Some(&(index as u32).to_variant()),
                );
                folders.append_item(&entry);
            }
            moves.append_submenu(Some("Move to folder"), &folders);
            let places: Vec<DropPlace> = entries
                .folders
                .into_iter()
                .map(|(_, place)| place)
                .collect();
            let action = gio::SimpleAction::new("move-into", Some(glib::VariantTy::UINT32));
            let told = self.moved.clone();
            action.connect_activate(move |_, index| {
                let place = index
                    .and_then(|index| index.get::<u32>())
                    .and_then(|index| places.get(index as usize));
                if let Some(place) = place {
                    tell_move(&told, moved, place.clone());
                }
            });
            actions.add_action(&action);
        }
        if let Some(moved) = entries.moved
            && entries.top
        {
            moves.append(Some("Move to the top"), Some("row.move-top"));
            let action = gio::SimpleAction::new("move-top", None);
            let told = self.moved.clone();
            action.connect_activate(move |_, _| tell_move(&told, moved, DropPlace::Top));
            actions.add_action(&action);
        }
        if moves.n_items() > 0 {
            menu.append_section(None, &moves);
        }
        let others = gio::Menu::new();
        for choice in entries.choices {
            let (label, name) = choice.entry();
            others.append(Some(label), Some(&format!("row.{name}")));
            let action = gio::SimpleAction::new(name, None);
            let told = self.chosen.clone();
            action.connect_activate(move |_, _| {
                let (told, choice) = (told.clone(), choice.clone());
                // Once the menu is closed: a name edited in the row takes
                // the focus, which the menu would take back as it closes.
                glib::idle_add_local_once(move || {
                    if let Some(chosen) = told.borrow().as_ref() {
                        chosen(choice);
                    }
                });
            });
            actions.add_action(&action);
        }
        menu.append_section(None, &others);
        row.insert_action_group("row", Some(&actions));
        let popover = gtk::PopoverMenu::from_model(Some(&menu));
        popover.set_has_arrow(false);
        popover.set_halign(gtk::Align::Start);
        popover.set_pointing_to(at.as_ref());
        popover.set_parent(row);
        popover.connect_closed(|popover| {
            let popover = popover.clone();
            // After GTK is done closing it.
            glib::idle_add_local_once(move || popover.unparent());
        });
        popover.popup();
        true
    }

    /// What the menu of `row` holds, if it has one: an album's, a tag's, or
    /// an album folder's.
    fn entries(&self, row: &gtk::ListBoxRow) -> Option<Entries> {
        let folder = self
            .album_folders
            .borrow()
            .iter()
            .find(|(_, known)| known == row)
            .map(|(name, _)| name.clone());
        if let Some(folder) = folder {
            // A folder only holds albums: there is nothing of it to move.
            return Some(Entries {
                moved: None,
                folders: Vec::new(),
                top: false,
                choices: vec![
                    RowChoice::Rename(folder.clone()),
                    RowChoice::Ungroup(folder),
                ],
            });
        }
        let listed = self.listed.borrow();
        let album = self
            .albums
            .borrow()
            .iter()
            .find(|(_, known)| known == row)
            .map(|(id, _)| *id);
        if let Some(album) = album {
            let now = listed.albums.iter().find(|known| known.id == album)?;
            let mut folders: Vec<(String, DropPlace)> = Vec::new();
            for folder in listed
                .albums
                .iter()
                .filter_map(|known| known.folder.as_ref())
            {
                if Some(folder) != now.folder.as_ref()
                    && !folders.iter().any(|(known, _)| known == folder)
                {
                    folders.push((folder.clone(), DropPlace::AlbumFolder(folder.clone())));
                }
            }
            let destination = Destination::Album(album);
            return Some(Entries {
                moved: Some(destination),
                folders,
                top: now.folder.is_some(),
                choices: vec![RowChoice::Delete(destination)],
            });
        }
        let tag = self
            .tags
            .borrow()
            .iter()
            .find(|(_, known)| known == row)
            .map(|(id, _)| *id)?;
        let tags = &listed.tags;
        let now = tags.iter().find(|known| known.id == tag)?;
        // The tags above `id`, nearest first, as far as the tree goes.
        let above = |id: TagId| {
            let mut above = Vec::new();
            let mut parent = tags.iter().find(|known| known.id == id)?.parent;
            while let Some(next) = parent.filter(|_| above.len() < tags.len()) {
                above.push(next);
                parent = tags.iter().find(|known| known.id == next)?.parent;
            }
            Some(above)
        };
        let name = |id: TagId| {
            tags.iter()
                .find(|known| known.id == id)
                .map(|known| &known.name)
        };
        // A tag with tags under it is a folder; not the tag's own, nor
        // the tag itself or one under it.
        let folders = tags
            .iter()
            .filter(|folder| {
                folder.id != tag
                    && Some(folder.id) != now.parent
                    && tags.iter().any(|other| other.parent == Some(folder.id))
            })
            .filter_map(|folder| {
                let mut path = above(folder.id)?;
                if path.contains(&tag) {
                    return None;
                }
                path.reverse();
                let mut names: Vec<&str> = path
                    .into_iter()
                    .filter_map(|id| name(id).map(String::as_str))
                    .collect();
                names.push(&folder.name);
                let place = DropPlace::Row(Destination::Tag(folder.id));
                Some((names.join(" › "), place))
            })
            .collect();
        let destination = Destination::Tag(tag);
        Some(Entries {
            moved: Some(destination),
            folders,
            top: now.parent.is_some(),
            choices: vec![RowChoice::Delete(destination)],
        })
    }
}

/// Tells `told` that `moved` goes to `place`, once the menu is closed.
fn tell_move(told: &Rc<RefCell<Option<Moved>>>, moved: Destination, place: DropPlace) {
    let told = Rc::clone(told);
    glib::idle_add_local_once(move || {
        if let Some(told) = told.borrow().as_ref() {
            told(moved, place);
        }
    });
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
