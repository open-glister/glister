// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The main window: the sidebar and the page shown, with the frosted
//! header and notes floating over their top and bottom. The pages are the
//! timeline, Favourites, Recently imported, No date, the Trash and the
//! albums, People and its people and groups, the settings, and the
//! Shotwell import, which an empty library opens. The viewer opens over them, from a timeline or a face.
//!
//! Going back is one path, for Esc and the back buttons alike: out of the
//! viewer's faces mode, out of the viewer, then to the previous page. On a
//! page reached from the sidebar, there is nowhere to go back to. Popovers
//! and dialogs take Esc first, to close themselves; then a selection takes
//! it, to clear itself.
//!
//! The timeline shown (Photos, Favourites, an album, or a person's photos)
//! has the window's selection actions ([`SelectionActions`]): in the header
//! while something is selected, and in the menu of a secondary click on a
//! picture. "Change date and time…" and the favourite's heart also work on
//! the picture the viewer shows, from its header, Ctrl+Shift+D or Ctrl+D.
//! The window stores what they change, favourites, albums and the Trash,
//! through the source, then shows the change everywhere without reading
//! the timeline again. Delete moves the selection, or the picture viewed,
//! to the Trash at once; in the Trash, it deletes for good, once
//! confirmed, as GNOME Files does.
//!
//! Ctrl+Z undoes the last change to favourites, albums, the Trash or
//! dates, and Ctrl+Shift+Z redoes it ([`crate::undo`]); the note after
//! such a change offers to undo it.

use std::{
    cell::{Cell, RefCell},
    cmp::Reverse,
    collections::{HashMap, HashSet},
    path::PathBuf,
    rc::{Rc, Weak},
    time::{Duration, Instant},
};

use gtk::{gio, glib, prelude::*};

use crate::{
    albums,
    collection_page::{Collection, CollectionPage},
    date_dialog, export_dialog,
    folder_import_page::{self, FolderImportPage},
    frame_profile,
    glass::{GlassFrame, Pane},
    header::{DEFAULT_STYLE, HEADER_HEIGHT, Header, set_view_controls},
    header_actions::{self, HeaderActions},
    import_page::ImportPage,
    name_chooser::{self, Choice},
    notifications::{NOTE_RADIUS, Notifications},
    people_pages::{PeopleContext, PeoplePages},
    people_source::{GroupId, PeopleSource, PersonId},
    scrubber::YearScrubber,
    selection_actions::{self, Action, Selected, SelectionActions},
    settings_page::SettingsPage,
    sidebar::{Destination, Sidebar},
    source::{
        Album, AlbumId, ItemId, LibraryChange, LibrarySource, LocalFuture, MediaKind, TimelineItem,
    },
    timeline_view::TimelineView,
    trash,
    undo::{Direction, Entry, History, Step, Taken, Writes},
    viewer::Viewer,
};

/// Space between the header and the first row beneath it.
const HEADER_CLEARANCE: f32 = 8.0;

/// The date bubble's corner radius, as its CSS draws it.
const BUBBLE_RADIUS: f32 = 8.0;

const DEFAULT_WIDTH: i32 = 1400;
const DEFAULT_HEIGHT: i32 = 900;

/// After People changed, how long before it is read again: a scan's
/// batches then cost one read each.
const PEOPLE_READ_PAUSE: Duration = Duration::from_millis(500);

/// What the window shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Photos,
    Favourites,
    RecentlyImported,
    NoDate,
    Trash,
    Album(AlbumId),
    People,
    Person(PersonId),
    Group(GroupId),
    Settings,
    Import,
    FolderImport,
}

impl Page {
    fn name(self) -> &'static str {
        match self {
            Page::Photos => "photos",
            Page::Favourites
            | Page::RecentlyImported
            | Page::NoDate
            | Page::Trash
            | Page::Album(_) => "collection",
            Page::People => "people",
            Page::Person(_) => "person",
            Page::Group(_) => "group",
            Page::Settings => "settings",
            Page::Import => "import",
            Page::FolderImport => "folder-import",
        }
    }

    fn is_people(self) -> bool {
        matches!(self, Page::People | Page::Person(_) | Page::Group(_))
    }

    /// The collection this page shows, if it shows one.
    fn collection(self) -> Option<Collection> {
        match self {
            Page::Favourites => Some(Collection::Favourites),
            Page::RecentlyImported => Some(Collection::RecentlyImported),
            Page::NoDate => Some(Collection::NoDate),
            Page::Trash => Some(Collection::Trash),
            Page::Album(album) => Some(Collection::Album(album)),
            _ => None,
        }
    }

    /// The sidebar's row for this page, if it has one.
    fn destination(self) -> Option<Destination> {
        match self {
            Page::Photos => Some(Destination::Photos),
            Page::Favourites => Some(Destination::Favourites),
            Page::RecentlyImported => Some(Destination::RecentlyImported),
            Page::NoDate => Some(Destination::NoDate),
            Page::Trash => Some(Destination::Trash),
            Page::Album(album) => Some(Destination::Album(album)),
            Page::Settings | Page::Import | Page::FolderImport => None,
            Page::People | Page::Person(_) | Page::Group(_) => Some(Destination::People),
        }
    }
}

/// Which page is shown, and the way back.
struct Navigation {
    stack: gtk::Stack,
    back: gtk::Button,
    title: gtk::Label,
    actions: HeaderActions,
    /// The header's slot for the page's controls.
    view_controls: gtk::Box,
    timeline_controls: gtk::Box,
    sidebar: Rc<Sidebar>,
    people: Option<Rc<PeoplePages>>,
    import: Rc<ImportPage>,
    folder_import: Rc<FolderImportPage>,
    viewer: Rc<Viewer>,
    /// The Photos timeline.
    photos: TimelineView,
    /// The timeline's items, which the other pages take theirs from.
    items: Rc<RefCell<Vec<TimelineItem>>>,
    /// The items in the Trash, in the timeline's order.
    trash: RefCell<Vec<TimelineItem>>,
    /// Favourites, the Trash, or an album.
    collection: CollectionPage,
    /// Every album, by name, as last read.
    albums: RefCell<Vec<Album>>,
    selection: SelectionActions,
    /// The window's header, which the viewer's replaces while open.
    header: gtk::Widget,
    /// The sidebar and the pages, out of focus's reach while the viewer
    /// is open.
    content: gtk::Widget,
    /// What had the focus when the viewer opened: it gets it back.
    return_focus: RefCell<Option<glib::WeakRef<gtk::Widget>>>,
    current: Cell<Page>,
    history: RefCell<Vec<Page>>,
    /// Whether People is on.
    enabled: Cell<bool>,
    source: Rc<dyn LibrarySource>,
    notifications: Notifications,
    /// How "Change date and time…" opens: as last used.
    date_mode: Rc<Cell<date_dialog::Mode>>,
    /// The size, quality and folder "Export…" last used.
    export_choices: Rc<RefCell<export_dialog::Choices>>,
    /// The changes Ctrl+Z undoes and Ctrl+Shift+Z redoes.
    undo_history: RefCell<History>,
    /// Those changes, and undo and redo, one at a time in the order asked.
    writes: Rc<Writes>,
}

impl Navigation {
    /// Goes to `page`; back returns here.
    fn go(self: &Rc<Self>, page: Page) {
        let current = self.current.get();
        if page == current {
            return;
        }
        self.history.borrow_mut().push(current);
        self.show(page);
    }

    /// Goes to `page` from the sidebar: back has nowhere to go.
    fn go_top(self: &Rc<Self>, page: Page) {
        self.history.borrow_mut().clear();
        self.show(page);
    }

    /// Goes back one level: Esc and every back button.
    fn back(self: &Rc<Self>) {
        if self.viewer.back() {
            return;
        }
        let previous = self.history.borrow_mut().pop();
        if let Some(page) = previous {
            self.show(page);
        }
    }

    /// Opens the viewer on `items` at `index`, from the timeline `origin`
    /// if any; `faces` opens it in the faces mode.
    fn open(
        self: &Rc<Self>,
        items: Vec<TimelineItem>,
        index: usize,
        origin: Option<&TimelineView>,
        faces: bool,
    ) {
        if !self.viewer.is_open() {
            let focus = self.content.root().and_then(|root| root.focus());
            self.return_focus
                .replace(focus.map(|widget| widget.downgrade()));
        }
        self.content.set_can_focus(false);
        self.header.set_visible(false);
        self.viewer.open(items, index, origin, faces);
        self.update_selection();
    }

    /// The viewer is closing: the window is usable again, and the focus
    /// returns where the viewer was opened from.
    fn viewer_closing(&self) {
        self.header.set_visible(true);
        self.content.set_can_focus(true);
        self.update_selection();
        if let Some(widget) = self
            .return_focus
            .take()
            .and_then(|widget| widget.upgrade())
            .filter(WidgetExt::is_drawable)
        {
            widget.grab_focus();
        }
    }

    fn show(self: &Rc<Self>, page: Page) {
        let started = Instant::now();
        self.current.set(page);
        self.history.borrow_mut().retain(|earlier| *earlier != page);
        self.back.set_visible(!self.history.borrow().is_empty());
        let mut timeline = page == Page::Photos || page.collection().is_some();
        let mut actions = Vec::new();
        // A person's Photos/Faces switch comes first, then the thumbnail
        // controls, the most permanent, next to the menu. With a person's
        // faces those hide and the switch moves right (maintainer's choice).
        let mut controls: Vec<gtk::Widget> = Vec::new();
        let title = match (page, &self.people) {
            (Page::Photos, _) => "Photos".to_owned(),
            (
                Page::Favourites
                | Page::RecentlyImported
                | Page::NoDate
                | Page::Trash
                | Page::Album(_),
                _,
            ) => self.collection_title(page),
            (Page::Settings, _) => "Settings".to_owned(),
            (Page::Import, _) => {
                actions = self.import.header_items();
                self.import.opened();
                "Import from Shotwell".to_owned()
            }
            (Page::FolderImport, _) => {
                actions = self.folder_import.header_items();
                "Import from Folder".to_owned()
            }
            (_, Some(people)) => {
                people.open(page);
                match page {
                    Page::Person(_) => {
                        actions = people.person.header_items(self.selection.header_items());
                        controls.push(people.person.view_switch());
                        controls.push(self.timeline_controls.clone().upcast());
                        timeline = !people.person.showing_faces();
                    }
                    Page::Group(_) => actions = people.group.header_items(),
                    _ => {}
                }
                people.title(page)
            }
            (_, None) => "People".to_owned(),
        };
        if page == Page::Photos {
            actions = self.selection.header_items();
            controls.push(self.timeline_controls.clone().upcast());
        }
        if let Some(collection) = page.collection() {
            self.collection.open(collection);
            actions = self.collection.header_items(self.selection.header_items());
            controls.push(self.timeline_controls.clone().upcast());
        }
        self.actions.set_items(actions);
        set_view_controls(&self.view_controls, &controls);
        self.title.set_label(&title);
        self.timeline_controls.set_visible(timeline);
        self.stack.set_visible_child_name(page.name());
        self.sidebar.select(page.destination());
        glister_profiler::profile!(
            "view: {} switched in {:.2}ms",
            page.name(),
            started.elapsed().as_secs_f64() * 1000.0
        );
        frame_profile::next_paint(
            &self.stack,
            started,
            format!("view: {} first painted", page.name()),
        );
        if page.is_people() {
            self.refresh();
        }
        self.refresh_collection();
    }

    /// The title of a collection's page.
    fn collection_title(&self, page: Page) -> String {
        match page {
            Page::Album(album) => self.album_name(album).unwrap_or_default(),
            Page::Trash => "Trash".to_owned(),
            Page::RecentlyImported => "Recently imported".to_owned(),
            Page::NoDate => "No date".to_owned(),
            _ => "Favourites".to_owned(),
        }
    }

    fn album_name(&self, album: AlbumId) -> Option<String> {
        self.albums
            .borrow()
            .iter()
            .find(|known| known.id == album)
            .map(|known| known.name.clone())
    }

    /// Shows the pictures of the collection shown, if one is: those taken
    /// from the timeline's items (the favourites, the undated, every item
    /// by import), the Trash's, or the album's, read again.
    fn refresh_collection(self: &Rc<Self>) {
        let page = self.current.get();
        let started = Instant::now();
        match page {
            Page::Trash => {
                let trash = self.trash.borrow().clone();
                let count = trash.len();
                self.collection.show(trash);
                glister_profiler::profile!(
                    "trash: {count} items shown in {:.2}ms",
                    started.elapsed().as_secs_f64() * 1000.0
                );
            }
            Page::Favourites | Page::RecentlyImported | Page::NoDate => {
                let Some(collection) = page.collection() else {
                    return;
                };
                let items = collection
                    .items_among(&self.items.borrow())
                    .unwrap_or_default();
                let count = items.len();
                self.collection.show(items);
                glister_profiler::profile!(
                    "{}: {count} items shown in {:.2}ms",
                    collection.name(),
                    started.elapsed().as_secs_f64() * 1000.0
                );
            }
            Page::Album(album) => {
                let source = self.source.clone();
                let navigation = Rc::downgrade(self);
                glib::spawn_future_local(async move {
                    let result = source.album_items(album).await;
                    let Some(navigation) = navigation.upgrade() else {
                        return;
                    };
                    let ids: HashSet<ItemId> = match result {
                        Ok(ids) => ids.into_iter().collect(),
                        Err(error) => {
                            navigation.notifications.show(&error);
                            return;
                        }
                    };
                    if navigation.current.get() != page {
                        return;
                    }
                    // In the timeline's order, which is the album's.
                    let items: Vec<TimelineItem> = navigation
                        .items
                        .borrow()
                        .iter()
                        .filter(|item| ids.contains(&item.id))
                        .cloned()
                        .collect();
                    let count = items.len();
                    navigation.collection.show(items);
                    glister_profiler::profile!(
                        "album: {count} items shown in {:.2}ms",
                        started.elapsed().as_secs_f64() * 1000.0
                    );
                });
            }
            _ => {}
        }
    }

    /// Reads the albums again, for the sidebar and the titles; leaves the
    /// page of an album that is gone.
    fn read_albums(self: &Rc<Self>) -> LocalFuture<()> {
        let source = self.source.clone();
        let navigation = Rc::downgrade(self);
        Box::pin(async move {
            let result = source.albums().await;
            let Some(navigation) = navigation.upgrade() else {
                return;
            };
            match result {
                Ok(albums) => navigation.albums_read(albums),
                Err(error) => navigation.notifications.show(&error),
            }
        })
    }

    fn albums_read(self: &Rc<Self>, albums: Vec<Album>) {
        self.sidebar.set_albums(&albums);
        let known: HashSet<AlbumId> = albums.iter().map(|album| album.id).collect();
        self.albums.replace(albums);
        let exists = |page: &Page| match page {
            Page::Album(album) => known.contains(album),
            _ => true,
        };
        self.history.borrow_mut().retain(exists);
        let current = self.current.get();
        if !exists(&current) {
            self.go_top(Page::Photos);
            return;
        }
        if let Page::Album(_) = current {
            self.title.set_label(&self.collection_title(current));
        }
        self.back.set_visible(!self.history.borrow().is_empty());
        self.sidebar.select(current.destination());
    }

    /// Runs `write`, a change the undo history follows, once those asked
    /// before it ran. Any Undo button shown goes: the next undo would no
    /// longer undo its action.
    fn write(&self, write: impl Future<Output = ()> + 'static) {
        self.notifications.withdraw_undo();
        self.writes.push(Box::pin(write));
    }

    /// Stores `change`, after the changes asked before it, then calls
    /// `done` with the items it changed; shows the error instead if it
    /// could not be stored.
    fn store(
        self: &Rc<Self>,
        change: LibraryChange,
        done: impl FnOnce(&Rc<Self>, Vec<ItemId>) + 'static,
    ) {
        let source = self.source.clone();
        let navigation = Rc::downgrade(self);
        self.write(async move {
            let result = source.change(change).await;
            let Some(navigation) = navigation.upgrade() else {
                return;
            };
            match result {
                Ok(changed) => done(&navigation, changed),
                Err(error) => navigation.notifications.show(&error),
            }
        });
    }

    /// Makes `ids` favourites, or no longer, then shows it everywhere.
    fn set_favourite(self: &Rc<Self>, ids: Vec<ItemId>, favourite: bool) {
        if ids.is_empty() {
            return;
        }
        let started = Instant::now();
        let change = LibraryChange::Favourite {
            items: ids.clone(),
            favourite,
        };
        // All of them show the change, even those that already had it.
        self.store(change, move |navigation, changed| {
            let count = ids.len();
            navigation.favourites_changed(&ids.into_iter().collect(), favourite);
            if !changed.is_empty() {
                let what = navigation.items_text(&changed);
                let what = if favourite {
                    format!("added {what} to the favourites")
                } else {
                    format!("removed {what} from the favourites")
                };
                // The heart shows it: no note.
                navigation.record(
                    Entry {
                        what,
                        undo: Step::Change(LibraryChange::Favourite {
                            items: changed.clone(),
                            favourite: !favourite,
                        }),
                        redo: Step::Change(LibraryChange::Favourite {
                            items: changed.clone(),
                            favourite,
                        }),
                        items: changed,
                    },
                    false,
                );
            }
            glister_profiler::profile!(
                "favourites: {count} items {} in {:.2}ms",
                if favourite { "added" } else { "removed" },
                started.elapsed().as_secs_f64() * 1000.0
            );
        });
    }

    /// `ids` are now favourites, or no longer: every timeline, the viewer
    /// and Favourites show it.
    fn favourites_changed(self: &Rc<Self>, ids: &HashSet<ItemId>, favourite: bool) {
        for item in self
            .items
            .borrow_mut()
            .iter_mut()
            .chain(self.trash.borrow_mut().iter_mut())
        {
            if ids.contains(&item.id) {
                item.favourite = favourite;
            }
        }
        let person = self.people.as_ref().map(|people| &people.person.timeline);
        for view in std::iter::once(&self.photos)
            .chain(std::iter::once(&self.collection.timeline))
            .chain(person)
        {
            view.set_favourite(ids, favourite);
        }
        self.viewer.set_favourite(ids, favourite);
        if self.current.get() == Page::Favourites {
            self.refresh_collection();
        }
        self.update_selection();
    }

    /// Asks which album, or a new one, to add `items` to, from the header's
    /// "Add to album…".
    fn choose_album(self: &Rc<Self>, items: Vec<TimelineItem>) {
        let Some(button) = self.selection.button(Action::AddToAlbum) else {
            return;
        };
        let entries = self
            .albums
            .borrow()
            .iter()
            .map(|album| (album.id, album.name.clone()))
            .collect();
        let navigation = Rc::downgrade(self);
        name_chooser::choose(
            &header_actions::anchor(&button),
            entries,
            "Album name, or one below",
            true,
            move |choice| {
                if let Some(navigation) = navigation.upgrade() {
                    navigation.add_to_album(choice, &items);
                }
            },
        );
    }

    fn add_to_album(self: &Rc<Self>, choice: Choice<AlbumId>, items: &[TimelineItem]) {
        let ids: Vec<ItemId> = items.iter().map(|item| item.id).collect();
        match choice {
            Choice::Existing(album) => {
                let name = self.album_name(album).unwrap_or_default();
                let change = LibraryChange::AddToAlbum { album, items: ids };
                self.store(change, move |navigation, added| {
                    if added.is_empty() {
                        navigation
                            .notifications
                            .show(&format!("Already in “{name}”."));
                        return;
                    }
                    let what = format!("added {} to “{name}”", navigation.items_text(&added));
                    navigation.record(
                        Entry {
                            what,
                            undo: Step::Change(LibraryChange::RemoveFromAlbum {
                                album,
                                items: added.clone(),
                            }),
                            redo: Step::Change(LibraryChange::AddToAlbum {
                                album,
                                items: added.clone(),
                            }),
                            items: added,
                        },
                        true,
                    );
                });
            }
            Choice::New(name) => {
                let what = albums::items_text(items);
                let source = self.source.clone();
                let navigation = Rc::downgrade(self);
                self.write(async move {
                    let result = source.create_album(name.clone(), ids.clone()).await;
                    let Some(navigation) = navigation.upgrade() else {
                        return;
                    };
                    match result {
                        // A new album holds all of them.
                        Ok(album) => {
                            navigation.record(
                                Entry {
                                    what: format!("added {what} to the new album “{name}”"),
                                    undo: Step::Change(LibraryChange::DeleteAlbum(album)),
                                    redo: Step::Change(LibraryChange::RestoreAlbum {
                                        album,
                                        name,
                                        items: ids,
                                    }),
                                    items: Vec::new(),
                                },
                                true,
                            );
                            navigation.read_albums().await;
                        }
                        Err(error) => navigation.notifications.show(&error),
                    }
                });
            }
        }
    }

    fn remove_from_album(self: &Rc<Self>, album: AlbumId, items: &[TimelineItem]) {
        let ids: Vec<ItemId> = items.iter().map(|item| item.id).collect();
        let name = self.album_name(album).unwrap_or_default();
        let change = LibraryChange::RemoveFromAlbum { album, items: ids };
        self.store(change, move |navigation, removed| {
            navigation.refresh_collection();
            if removed.is_empty() {
                navigation
                    .notifications
                    .show(&format!("Already out of “{name}”."));
                return;
            }
            let what = format!("removed {} from “{name}”", navigation.items_text(&removed));
            navigation.record(
                Entry {
                    what,
                    undo: Step::Change(LibraryChange::AddToAlbum {
                        album,
                        items: removed.clone(),
                    }),
                    redo: Step::Change(LibraryChange::RemoveFromAlbum {
                        album,
                        items: removed.clone(),
                    }),
                    items: removed,
                },
                true,
            );
        });
    }

    /// Reads the Trash again, for the sidebar and the Trash's page.
    fn read_trash(self: &Rc<Self>) -> LocalFuture<()> {
        let source = self.source.clone();
        let navigation = Rc::downgrade(self);
        Box::pin(async move {
            let result = source.trash().await;
            let Some(navigation) = navigation.upgrade() else {
                return;
            };
            match result {
                Ok(trash) => {
                    navigation.set_trash(trash);
                    navigation.refresh_collection();
                }
                Err(error) => navigation.notifications.show(&error),
            }
        })
    }

    /// The Trash holds `trash` now; the sidebar counts it.
    fn set_trash(&self, trash: Vec<TimelineItem>) {
        self.sidebar.set_trash_count(trash.len());
        self.trash.replace(trash);
    }

    /// The timeline's items changed: Photos, its counts and the collection
    /// shown follow them.
    fn timeline_changed(self: &Rc<Self>) {
        let items = self.items.borrow().clone();
        let videos = items
            .iter()
            .filter(|item| matches!(item.kind, MediaKind::Video { .. }))
            .count();
        self.sidebar.set_counts(items.len() - videos, videos);
        self.sidebar
            .set_no_date_count(items.iter().filter(|item| !item.dated).count());
        self.photos.set_items(items);
        self.refresh_collection();
    }

    /// Moves `items` to the Trash, then out of every other view, the
    /// viewer's included. Nothing asks first: they can come back.
    fn move_to_trash(self: &Rc<Self>, items: Vec<TimelineItem>) {
        if items.is_empty() {
            return;
        }
        let started = Instant::now();
        let ids = items.iter().map(|item| item.id).collect();
        self.store(LibraryChange::MoveToTrash(ids), move |navigation, moved| {
            // Those already in the Trash, or gone, are not moved.
            let items = navigation.trashed(&moved.iter().copied().collect());
            if items.is_empty() {
                return;
            }
            navigation.record(
                Entry {
                    what: format!("moved {} to the Trash", albums::items_text(&items)),
                    undo: Step::Change(LibraryChange::Restore(moved.clone())),
                    redo: Step::Change(LibraryChange::MoveToTrash(moved.clone())),
                    items: moved,
                },
                true,
            );
            glister_profiler::profile!(
                "trash: {} items moved in {:.2}ms",
                items.len(),
                started.elapsed().as_secs_f64() * 1000.0
            );
        });
    }

    /// `gone` went to the Trash: out of the timeline and every view, the
    /// viewer's included, and into the Trash's. Returns those of them the
    /// timeline held.
    fn trashed(self: &Rc<Self>, gone: &HashSet<ItemId>) -> Vec<TimelineItem> {
        let (items, kept): (Vec<TimelineItem>, Vec<TimelineItem>) = self
            .items
            .take()
            .into_iter()
            .partition(|item| gone.contains(&item.id));
        self.items.replace(kept);
        if items.is_empty() {
            return items;
        }
        let mut trash = self.trash.take();
        merge(&mut trash, &items);
        self.set_trash(trash);
        self.timeline_changed();
        // A person's photos are read again with People; until then,
        // these leave them too.
        if let Some(people) = &self.people {
            let person = &people.person.timeline;
            let theirs = person.items();
            if theirs.iter().any(|item| gone.contains(&item.id)) {
                person.set_items(
                    theirs
                        .into_iter()
                        .filter(|item| !gone.contains(&item.id))
                        .collect(),
                );
            }
        }
        self.viewer.remove(gone);
        self.refresh();
        self.update_selection();
        items
    }

    /// Takes `items` out of the Trash, back into the timeline and the
    /// pages that show them.
    fn restore(self: &Rc<Self>, items: Vec<TimelineItem>) {
        if items.is_empty() {
            return;
        }
        let started = Instant::now();
        let ids = items.iter().map(|item| item.id).collect();
        self.store(LibraryChange::Restore(ids), move |navigation, restored| {
            let items = navigation.restored(&restored.iter().copied().collect());
            if items.is_empty() {
                return;
            }
            navigation.record(
                Entry {
                    what: format!("restored {}", albums::items_text(&items)),
                    undo: Step::Change(LibraryChange::MoveToTrash(restored.clone())),
                    redo: Step::Change(LibraryChange::Restore(restored.clone())),
                    items: restored,
                },
                true,
            );
            glister_profiler::profile!(
                "trash: {} items restored in {:.2}ms",
                items.len(),
                started.elapsed().as_secs_f64() * 1000.0
            );
        });
    }

    /// `back` left the Trash: back into the timeline and the pages that
    /// show it, and out of the viewer of the Trash. Returns those of them
    /// the Trash held.
    fn restored(self: &Rc<Self>, back: &HashSet<ItemId>) -> Vec<TimelineItem> {
        let (items, kept): (Vec<TimelineItem>, Vec<TimelineItem>) = self
            .trash
            .take()
            .into_iter()
            .partition(|item| back.contains(&item.id));
        self.set_trash(kept);
        // Out of the Trash's viewer; no other one shows them.
        self.viewer.remove(back);
        if items.is_empty() {
            return items;
        }
        merge(&mut self.items.borrow_mut(), &items);
        self.timeline_changed();
        self.refresh();
        self.update_selection();
        items
    }

    /// Deletes `items`, which are in the Trash, for good once confirmed;
    /// `all`, they are the whole Trash. Those whose file could not be
    /// deleted stay in it, and the note says so.
    fn delete_for_good(self: &Rc<Self>, items: Vec<TimelineItem>, all: bool) {
        if items.is_empty() {
            return;
        }
        let parent = self.stack.root().and_downcast::<gtk::Window>();
        let source = self.source.clone();
        let navigation = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            if !trash::confirm_delete(parent, &items, all).await {
                return;
            }
            let Some(asked) = navigation.upgrade() else {
                return;
            };
            // After the changes asked before: the history then holds
            // none of them in flight.
            asked.write(async move {
                let started = Instant::now();
                let result = source
                    .delete_for_good(items.iter().map(|item| item.id).collect())
                    .await;
                let Some(navigation) = navigation.upgrade() else {
                    return;
                };
                let deleted: HashSet<ItemId> = match result {
                    Ok(deleted) => deleted.into_iter().collect(),
                    Err(error) => {
                        navigation.notifications.show(&error);
                        return;
                    }
                };
                // Undo can no longer bring them back, nor reach new items
                // given their ids.
                navigation.undo_history.borrow_mut().deleted(&deleted);
                let (gone, kept): (Vec<TimelineItem>, Vec<TimelineItem>) = items
                    .into_iter()
                    .partition(|item| deleted.contains(&item.id));
                let mut remaining = navigation.trash.take();
                remaining.retain(|item| !deleted.contains(&item.id));
                navigation.set_trash(remaining);
                navigation.refresh_collection();
                navigation.viewer.remove(&deleted);
                navigation.update_selection();
                navigation
                    .notifications
                    .show(&trash::deleted_note(&gone, &kept));
                glister_profiler::profile!(
                    "trash: {} items deleted for good, {} kept, in {:.2}ms",
                    gone.len(),
                    kept.len(),
                    started.elapsed().as_secs_f64() * 1000.0
                );
            });
        });
    }

    /// Delete in the viewer: the picture shown goes to the Trash, or, in
    /// the Trash, is deleted for good once confirmed. Whether one is shown.
    fn delete_shown(self: &Rc<Self>) -> bool {
        let Some(item) = self.viewer.shown() else {
            return false;
        };
        let trashed = self.trash.borrow().iter().any(|known| known.id == item.id);
        if trashed {
            self.delete_for_good(vec![item], false);
        } else {
            self.move_to_trash(vec![item]);
        }
        true
    }

    /// Asks for a new album's name, from the sidebar's "New album", then
    /// opens it.
    fn new_album(self: &Rc<Self>) {
        // "New album" is not a page: the sidebar marks the page shown again.
        self.sidebar.select(self.current.get().destination());
        let navigation = Rc::downgrade(self);
        albums::ask_name(&self.sidebar.new_album_row(), "", "Create", move |name| {
            let Some(navigation) = navigation.upgrade() else {
                return;
            };
            let (source, weak) = (navigation.source.clone(), Rc::downgrade(&navigation));
            navigation.write(async move {
                let result = source.create_album(name.clone(), Vec::new()).await;
                let Some(navigation) = weak.upgrade() else {
                    return;
                };
                match result {
                    Ok(album) => {
                        // Its page shows it: no note.
                        navigation.record(
                            Entry {
                                what: format!("created the album “{name}”"),
                                undo: Step::Change(LibraryChange::DeleteAlbum(album)),
                                redo: Step::Change(LibraryChange::RestoreAlbum {
                                    album,
                                    name,
                                    items: Vec::new(),
                                }),
                                items: Vec::new(),
                            },
                            false,
                        );
                        navigation.read_albums().await;
                        navigation.go_top(Page::Album(album));
                    }
                    Err(error) => navigation.notifications.show(&error),
                }
            });
        });
    }

    /// Asks for the album shown's new name, from its Rename button.
    fn rename_album(self: &Rc<Self>) {
        let Page::Album(album) = self.current.get() else {
            return;
        };
        let old = self.album_name(album).unwrap_or_default();
        let navigation = Rc::downgrade(self);
        albums::ask_name(
            &header_actions::anchor(&self.collection.rename),
            &old.clone(),
            "Rename",
            move |name| {
                let Some(navigation) = navigation.upgrade().filter(|_| name != old) else {
                    return;
                };
                let change = LibraryChange::RenameAlbum {
                    album,
                    name: name.clone(),
                };
                let old = old.clone();
                navigation.store(change, move |navigation, _| {
                    // The sidebar and the title show it: no note.
                    navigation.record(
                        Entry {
                            what: format!("renamed the album “{old}” to “{name}”"),
                            undo: Step::Change(LibraryChange::RenameAlbum { album, name: old }),
                            redo: Step::Change(LibraryChange::RenameAlbum { album, name }),
                            items: Vec::new(),
                        },
                        false,
                    );
                    glib::spawn_future_local(navigation.read_albums());
                });
            },
        );
    }

    /// Deletes the album shown, once confirmed; its pictures stay.
    fn delete_album(self: &Rc<Self>) {
        let Page::Album(album) = self.current.get() else {
            return;
        };
        let name = self.album_name(album).unwrap_or_default();
        let parent = self.stack.root().and_downcast::<gtk::Window>();
        let navigation = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            if !albums::confirm_delete(parent, &name).await {
                return;
            }
            if let Some(navigation) = navigation.upgrade() {
                navigation.store(
                    LibraryChange::DeleteAlbum(album),
                    move |navigation, held| {
                        navigation.record(
                            Entry {
                                what: format!("deleted the album “{name}”"),
                                undo: Step::Change(LibraryChange::RestoreAlbum {
                                    album,
                                    name: name.clone(),
                                    items: held,
                                }),
                                redo: Step::Change(LibraryChange::DeleteAlbum(album)),
                                items: Vec::new(),
                            },
                            true,
                        );
                        // Leaves its page.
                        glib::spawn_future_local(navigation.read_albums());
                    },
                );
            }
        });
    }

    /// Reads People again for the page shown, going elsewhere if that
    /// page's person or group is gone.
    fn refresh(self: &Rc<Self>) {
        let Some(people) = self.people.clone() else {
            return;
        };
        if !self.enabled.get() {
            return;
        }
        let navigation = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let Some(page) = navigation
                .upgrade()
                .map(|navigation| navigation.current.get())
            else {
                return;
            };
            if let Some(instead) = people.refresh(page).await
                && let Some(navigation) = navigation.upgrade()
                && navigation.current.get() == page
            {
                navigation.show(instead);
            } else if let Some(navigation) = navigation.upgrade()
                && navigation.current.get() == page
                && page.is_people()
            {
                // The person's name may have changed.
                navigation.title.set_label(&people.title(page));
            }
        });
    }

    /// The timeline shown, if any, and not under the viewer: Photos, or a
    /// person's photos.
    fn shown_timeline(&self) -> Option<TimelineView> {
        if self.viewer.is_open() {
            return None;
        }
        let person = self.people.as_ref().map(|people| &people.person.timeline);
        std::iter::once(&self.photos)
            .chain(std::iter::once(&self.collection.timeline))
            .chain(person)
            .find(|view| view.is_mapped())
            .cloned()
    }

    /// The selection actions follow the selection of the timeline shown.
    fn update_selection(&self) {
        let selected = self.shown_timeline().map(|view| Selected {
            count: view.selection_count(),
            total: view.item_count(),
            single: view.single_selected().map(|(_, item)| item),
            favourites: view.selected_favourites(),
            album: view == self.collection.timeline && matches!(self.current.get(), Page::Album(_)),
            trash: view == self.collection.timeline && self.current.get() == Page::Trash,
            people: self.enabled.get(),
        });
        self.selection.update(selected.as_ref());
    }

    /// Clears the selection of the timeline shown. Whether it had one.
    fn clear_selection(&self) -> bool {
        self.shown_timeline()
            .is_some_and(|view| view.clear_selection())
    }

    /// Does `action` on the selection of the timeline shown.
    fn act(self: &Rc<Self>, action: Action) {
        let Some(view) = self.shown_timeline() else {
            return;
        };
        match action {
            Action::Open | Action::Faces => {
                if let Some((index, _)) = view.single_selected() {
                    self.open(
                        view.items(),
                        index as usize,
                        Some(&view),
                        action == Action::Faces,
                    );
                }
            }
            Action::ChangeDate => self.change_dates(view.selected_items()),
            Action::Export => self.export(view.selected_items()),
            Action::SelectAll => view.select_all(),
            Action::SelectNone => {
                view.clear_selection();
            }
            Action::AddFavourite | Action::RemoveFavourite => {
                let ids = view.selected_items().iter().map(|item| item.id).collect();
                self.set_favourite(ids, action == Action::AddFavourite);
            }
            Action::AddToAlbum => self.choose_album(view.selected_items()),
            Action::RemoveFromAlbum => {
                if let Page::Album(album) = self.current.get() {
                    self.remove_from_album(album, &view.selected_items());
                }
            }
            Action::MoveToTrash => self.move_to_trash(view.selected_items()),
            Action::Restore => self.restore(view.selected_items()),
            Action::DeleteForGood => self.delete_for_good(view.selected_items(), false),
        }
    }

    /// Opens "Export…" for `items`, in timeline order.
    fn export(self: &Rc<Self>, items: Vec<TimelineItem>) {
        let Some(window) = self.stack.root().and_downcast::<gtk::Window>() else {
            return;
        };
        glister_profiler::profile!("export: dialog opened for {} items", items.len());
        export_dialog::open(
            &window,
            Rc::clone(&self.source),
            &self.notifications,
            items,
            Rc::clone(&self.export_choices),
        );
    }

    /// Opens "Change date and time…" for `items`, in timeline order, then
    /// changes them as the user chose. The timeline then reloads, with the
    /// selection kept, and the viewer shows the new date.
    fn change_dates(self: &Rc<Self>, items: Vec<TimelineItem>) {
        let Some(window) = self.stack.root().and_downcast::<gtk::Window>() else {
            return;
        };
        let navigation = Rc::downgrade(self);
        let changing = items.clone();
        let mode = Rc::clone(&self.date_mode);
        date_dialog::open(&window, items, mode, move |ids, change| {
            let Some(asked) = navigation.upgrade() else {
                return;
            };
            let source = asked.source.clone();
            let (navigation, items) = (navigation.clone(), changing.clone());
            asked.write(async move {
                let changed = source.change_dates(ids, change).await;
                let Some(navigation) = navigation.upgrade() else {
                    return;
                };
                match changed {
                    Ok(changed) => {
                        navigation.viewer.dates_changed(&changed.times);
                        let ids: Vec<ItemId> = changed.times.iter().map(|(id, _)| *id).collect();
                        let known: HashSet<ItemId> = ids.iter().copied().collect();
                        let items: Vec<TimelineItem> = items
                            .into_iter()
                            .filter(|item| known.contains(&item.id))
                            .collect();
                        if ids.is_empty() {
                            // Nothing to undo either: the history stays.
                            navigation.notifications.show("Already at that date.");
                            return;
                        }
                        navigation.record(
                            Entry {
                                what: date_dialog::changed_what(&items),
                                undo: Step::Dates(changed.before),
                                redo: Step::Dates(changed.after),
                                items: ids,
                            },
                            true,
                        );
                    }
                    Err(error) => navigation.notifications.show(&error),
                }
            });
        });
    }

    /// Records `entry`, an action just done, as the next to undo. `noted`:
    /// a note says what it did, with an Undo button unless more changes
    /// wait to run (the button would then undo another action). Otherwise
    /// any Undo button shown goes, as it would now undo this action
    /// instead.
    fn record(self: &Rc<Self>, entry: Entry, noted: bool) {
        let what = sentence(&entry.what);
        let id = self.undo_history.borrow_mut().record(entry);
        if !noted {
            self.notifications.withdraw_undo();
        } else if self.writes.none_waiting() {
            let navigation = Rc::downgrade(self);
            self.notifications.show_undoable(&what, move || {
                if let Some(navigation) = navigation.upgrade() {
                    navigation.go_through_history(Direction::Undo, move |history| {
                        history.take_to_undo(id)
                    });
                }
            });
        } else {
            self.notifications.show(&what);
        }
    }

    /// Undoes the last action done, or redoes the last one undone, once
    /// the changes asked before are stored, then says so.
    fn undo_or_redo(self: &Rc<Self>, direction: Direction) {
        self.go_through_history(direction, move |history| history.take(direction));
    }

    /// Takes `direction` the entry `take` gives, once the changes asked
    /// before are stored, then says so.
    fn go_through_history(
        self: &Rc<Self>,
        direction: Direction,
        take: impl FnOnce(&mut History) -> Option<Taken> + 'static,
    ) {
        let navigation = Rc::downgrade(self);
        self.write(async move {
            let started = Instant::now();
            let Some(taken) = navigation
                .upgrade()
                .and_then(|navigation| take(&mut navigation.undo_history.borrow_mut()))
            else {
                return;
            };
            let step = taken.entry.step(direction).clone();
            let result = Self::apply(navigation.clone(), step).await;
            let (Some(navigation), Some(result)) = (navigation.upgrade(), result) else {
                return;
            };
            let mut history = navigation.undo_history.borrow_mut();
            match result {
                Ok(()) => {
                    let done = match direction {
                        Direction::Undo => "Undid",
                        Direction::Redo => "Redid",
                    };
                    navigation
                        .notifications
                        .show(&format!("{done}: {}.", taken.entry.what));
                    glister_profiler::profile!(
                        "undo: {done} {} items in {:.2}ms",
                        taken.entry.items.len(),
                        started.elapsed().as_secs_f64() * 1000.0
                    );
                    history.finished(taken, direction);
                }
                Err(error) => {
                    navigation.notifications.show(&error);
                    history.failed(taken, direction);
                }
            }
        });
    }

    /// Stores `step` and shows it everywhere: whether it was stored, or
    /// the error. `None` once the window is gone.
    fn apply(navigation: Weak<Self>, step: Step) -> LocalFuture<Option<Result<(), String>>> {
        Box::pin(async move {
            let source = navigation.upgrade()?.source.clone();
            match step {
                Step::Change(change) => {
                    let result = source.change(change.clone()).await;
                    let navigation = navigation.upgrade()?;
                    Some(result.map(|changed| navigation.show_change(&change, changed)))
                }
                Step::Dates(dates) => {
                    let result = source.restore_dates(dates).await;
                    // The timeline is read again, with the dates put back.
                    let navigation = navigation.upgrade()?;
                    Some(result.map(|times| navigation.viewer.dates_changed(&times)))
                }
            }
        })
    }

    /// `change`, stored, changed `changed`: every view shows it.
    fn show_change(self: &Rc<Self>, change: &LibraryChange, changed: Vec<ItemId>) {
        let changed: HashSet<ItemId> = changed.into_iter().collect();
        match change {
            LibraryChange::Favourite { favourite, .. } => {
                self.favourites_changed(&changed, *favourite);
            }
            LibraryChange::AddToAlbum { .. } | LibraryChange::RemoveFromAlbum { .. } => {
                self.refresh_collection();
            }
            LibraryChange::RenameAlbum { .. }
            | LibraryChange::DeleteAlbum(_)
            | LibraryChange::RestoreAlbum { .. } => {
                glib::spawn_future_local(self.read_albums());
            }
            LibraryChange::MoveToTrash(_) => {
                self.trashed(&changed);
            }
            LibraryChange::Restore(_) => {
                self.restored(&changed);
            }
        }
    }

    /// What `ids` are, in a sentence, from the timeline's and the Trash's
    /// items: "2 photos and 1 video".
    fn items_text(&self, ids: &[ItemId]) -> String {
        let ids: HashSet<ItemId> = ids.iter().copied().collect();
        let items: Vec<TimelineItem> = self
            .items
            .borrow()
            .iter()
            .chain(self.trash.borrow().iter())
            .filter(|item| ids.contains(&item.id))
            .cloned()
            .collect();
        albums::items_text(&items)
    }

    /// Imports `folder`, or a folder the user chooses. A library without a
    /// folder to copy into is given one first. While a folder is read or
    /// imported, shows it instead.
    fn import_folder(self: &Rc<Self>, folder: Option<PathBuf>) {
        if self.folder_import.busy() {
            self.go(Page::FolderImport);
            return;
        }
        let parent = self.stack.root().and_downcast::<gtk::Window>();
        let (source, notifications) = (self.source.clone(), self.notifications.clone());
        let navigation = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            match source.library_folder().await {
                Ok(Some(_)) => {}
                Ok(None) => {
                    let Some(root) =
                        folder_import_page::choose_library_folder(parent.clone()).await
                    else {
                        return;
                    };
                    if let Err(error) = source.set_library_folder(root).await {
                        notifications.show(&error);
                        return;
                    }
                }
                Err(error) => {
                    notifications.show(&error);
                    return;
                }
            }
            let folder = match folder {
                Some(folder) => Some(folder),
                None => folder_import_page::choose_folder(parent).await,
            };
            if let (Some(folder), Some(navigation)) = (folder, navigation.upgrade()) {
                navigation.go(Page::FolderImport);
                navigation.folder_import.scan(folder);
            }
        });
    }

    /// People was turned on or off, or deleted.
    fn set_enabled(self: &Rc<Self>, on: bool) {
        self.enabled.set(on);
        self.viewer.set_people_enabled(on);
        self.update_selection();
        let Some(people) = &self.people else {
            return;
        };
        if on {
            self.sidebar.set_people(Some(0));
            self.refresh();
        } else {
            self.sidebar.set_people(None);
            people.clear();
            self.history.borrow_mut().retain(|page| !page.is_people());
            if self.current.get().is_people() {
                self.show(Page::Photos);
            } else if self.current.get() == Page::Settings && self.history.borrow().is_empty() {
                // Back has to lead somewhere: Photos.
                self.history.borrow_mut().push(Page::Photos);
            }
        }
    }
}

/// `what` as a sentence: "moved 2 photos to the Trash" becomes "Moved 2
/// photos to the Trash."
fn sentence(what: &str) -> String {
    let mut characters = what.chars();
    let first = characters
        .next()
        .map(|first| first.to_uppercase().to_string());
    format!("{}{}.", first.unwrap_or_default(), characters.as_str())
}

/// Adds `added` to `items`, in place of any with the same id, keeping the
/// timeline's order: newest first, then the highest id first, as the
/// library orders them.
fn merge(items: &mut Vec<TimelineItem>, added: &[TimelineItem]) {
    let ids: HashSet<ItemId> = added.iter().map(|item| item.id).collect();
    items.retain(|item| !ids.contains(&item.id));
    items.extend_from_slice(added);
    items.sort_by_key(|item| Reverse((item.captured_at, item.id)));
}

/// Whether the focus of `window` is in a text field, where shortcuts that
/// edit text (Ctrl+A, Delete) belong to the field.
fn typing(window: &gtk::Widget) -> bool {
    window
        .root()
        .and_then(|root| root.focus())
        .is_some_and(|focus| focus.is::<gtk::Editable>())
}

/// Opens the viewer on an item of `view` when it is activated.
fn open_on_activation(view: &TimelineView, navigation: Weak<Navigation>) {
    view.connect_item_activated(move |view, index| {
        if let Some(navigation) = navigation.upgrade() {
            navigation.open(view.items(), index as usize, Some(view), false);
        }
    });
}

/// Follows the selection of `view`, which `host` holds: the selection
/// actions apply to it while it is shown, and its pictures' menu lists
/// them, hanging from `host`.
fn follow_selection(view: &TimelineView, host: &gtk::Box, navigation: &Rc<Navigation>) {
    let update = {
        let navigation = Rc::downgrade(navigation);
        move |_: &TimelineView| {
            if let Some(navigation) = navigation.upgrade() {
                navigation.update_selection();
            }
        }
    };
    view.connect_selection_changed(update.clone());
    view.connect_map(update.clone());
    view.connect_unmap(update);
    let host = host.downgrade();
    let navigation = Rc::downgrade(navigation);
    view.connect_context_menu(move |view, x, y| {
        let (Some(host), Some(navigation)) = (host.upgrade(), navigation.upgrade()) else {
            return;
        };
        let Some(point) = view.compute_point(&host, &gtk::graphene::Point::new(x as f32, y as f32))
        else {
            return;
        };
        let menu = gtk::PopoverMenu::from_model(Some(&navigation.selection.menu));
        menu.set_has_arrow(false);
        menu.set_halign(gtk::Align::Start);
        menu.set_pointing_to(Some(&gtk::gdk::Rectangle::new(
            point.x() as i32,
            point.y() as i32,
            1,
            1,
        )));
        menu.set_parent(&host);
        menu.connect_closed(|menu| {
            let menu = menu.clone();
            glib::idle_add_local_once(move || menu.unparent());
        });
        menu.popup();
    });
}

pub fn build(
    app: &gtk::Application,
    source: Rc<dyn LibrarySource>,
    people: Option<Rc<dyn PeopleSource>>,
    origin: Option<glister_profiler::ProfileScope>,
) -> gtk::ApplicationWindow {
    let window = gtk::ApplicationWindow::new(app);
    window.set_title(Some("Glister"));
    window.set_default_size(DEFAULT_WIDTH, DEFAULT_HEIGHT);
    // The frosted header inside the content is the title bar. An empty,
    // hidden titlebar widget keeps GTK's client-side frame (shadow,
    // rounded corners, resize edges) without a title bar of its own.
    let no_titlebar = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    no_titlebar.set_visible(false);
    window.set_titlebar(Some(&no_titlebar));

    let top_inset = HEADER_HEIGHT as f32 + HEADER_CLEARANCE;
    let view = TimelineView::new(source.clone(), top_inset, origin);
    let scroller = gtk::ScrolledWindow::new();
    scroller.set_child(Some(&view));
    scroller.set_hscrollbar_policy(gtk::PolicyType::Never);
    // The year scrubber stands in for the scrollbar.
    scroller.set_vscrollbar_policy(gtk::PolicyType::External);
    scroller.set_hexpand(true);

    let bubble = gtk::Label::new(None);
    bubble.add_css_class("date-bubble");
    let scrubber = YearScrubber::new(&view, &scroller.vadjustment(), &bubble, top_inset);
    let sidebar = Rc::new(Sidebar::new(HEADER_HEIGHT + HEADER_CLEARANCE as i32));

    let photos = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    photos.append(&scroller);
    photos.append(&scrubber);
    let stack = gtk::Stack::new();
    stack.add_css_class("pages");
    stack.set_hexpand(true);
    stack.add_named(&photos, Some(Page::Photos.name()));

    let pages_and_sidebar = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    pages_and_sidebar.append(&sidebar.widget);
    pages_and_sidebar.append(&stack);

    let header = Header::new("Photos");
    let notifications = Notifications::new();
    let context = people
        .map(|people| PeopleContext::new(people, notifications.clone(), header.pending.clone()));
    let viewer = Viewer::new(source.clone(), context.as_ref(), &notifications);
    let content = gtk::Overlay::new();
    content.set_child(Some(&pages_and_sidebar));
    content.add_overlay(&viewer.widget);
    let frame = GlassFrame::new(&content);
    frame.add_pane(&header.widget, Pane::Frosted { corner_radius: 0.0 });
    frame.add_pane(
        &bubble,
        Pane::Frosted {
            corner_radius: BUBBLE_RADIUS,
        },
    );
    frame.add_pane(
        &notifications.widget,
        Pane::Frosted {
            corner_radius: NOTE_RADIUS,
        },
    );
    window.set_child(Some(&frame));

    // The timeline's items, which the other pages take theirs from.
    let items: Rc<RefCell<Vec<TimelineItem>>> = Rc::default();
    let collection = CollectionPage::new(source.clone(), top_inset);
    let collection_host = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    collection_host.append(&collection.widget);
    stack.add_named(&collection_host, Some(Page::Favourites.name()));
    let pages = context.as_ref().map(|context| {
        PeoplePages::new(
            Rc::clone(context),
            source.clone(),
            Rc::clone(&sidebar),
            Rc::clone(&items),
            top_inset,
            header.timeline_controls.clone().upcast(),
        )
    });
    let import = ImportPage::new(source.clone(), &notifications, top_inset as i32);
    stack.add_named(&import.widget, Some(Page::Import.name()));
    let folder_import = FolderImportPage::new(source.clone(), &notifications, top_inset as i32);
    stack.add_named(&folder_import.widget, Some(Page::FolderImport.name()));
    let navigation = Rc::new_cyclic(|weak: &Weak<Navigation>| Navigation {
        stack: stack.clone(),
        back: header.back.clone(),
        title: header.title.clone(),
        actions: header.actions.clone(),
        view_controls: header.view_controls.clone(),
        timeline_controls: header.timeline_controls.clone(),
        sidebar: Rc::clone(&sidebar),
        people: pages.clone(),
        import: Rc::clone(&import),
        folder_import: Rc::clone(&folder_import),
        viewer: Rc::clone(&viewer),
        photos: view.clone(),
        items: Rc::clone(&items),
        trash: RefCell::default(),
        collection,
        albums: RefCell::default(),
        selection: SelectionActions::new({
            let weak = weak.clone();
            move |action| {
                if let Some(navigation) = weak.upgrade() {
                    navigation.act(action);
                }
            }
        }),
        header: header.widget.clone().upcast(),
        content: pages_and_sidebar.clone().upcast(),
        return_focus: RefCell::default(),
        current: Cell::new(Page::Photos),
        history: RefCell::default(),
        enabled: Cell::new(false),
        source: source.clone(),
        notifications: notifications.clone(),
        date_mode: Rc::default(),
        export_choices: Rc::default(),
        undo_history: RefCell::default(),
        writes: Rc::default(),
    });
    window.insert_action_group(selection_actions::GROUP, Some(&navigation.selection.group));
    navigation
        .actions
        .set_items(navigation.selection.header_items());
    follow_selection(&view, &photos, &navigation);
    follow_selection(
        &navigation.collection.timeline,
        &collection_host,
        &navigation,
    );
    open_on_activation(&navigation.collection.timeline, Rc::downgrade(&navigation));
    let weak = Rc::downgrade(&navigation);
    navigation.collection.rename.connect_clicked(move |_| {
        if let Some(navigation) = weak.upgrade() {
            navigation.rename_album();
        }
    });
    let weak = Rc::downgrade(&navigation);
    navigation.collection.delete.connect_clicked(move |_| {
        if let Some(navigation) = weak.upgrade() {
            navigation.delete_album();
        }
    });
    let weak = Rc::downgrade(&navigation);
    navigation.collection.empty_trash.connect_clicked(move |_| {
        if let Some(navigation) = weak.upgrade() {
            let trash = navigation.trash.borrow().clone();
            navigation.delete_for_good(trash, true);
        }
    });
    let weak = Rc::downgrade(&navigation);
    viewer.connect_favourite(move |item, favourite| {
        if let Some(navigation) = weak.upgrade() {
            navigation.set_favourite(vec![item], favourite);
        }
    });
    glib::spawn_future_local(navigation.read_albums());
    glib::spawn_future_local(navigation.read_trash());
    let weak_viewer = Rc::downgrade(&viewer);
    let weak = Rc::downgrade(&navigation);
    let settings = SettingsPage::new(
        source.clone(),
        context.as_ref(),
        &notifications,
        top_inset as i32,
        move |blurred| {
            if let Some(viewer) = weak_viewer.upgrade() {
                viewer.set_blurred(blurred);
            }
        },
        move |on| {
            if let Some(navigation) = weak.upgrade() {
                navigation.set_enabled(on);
            }
        },
    );
    stack.add_named(&settings.widget, Some(Page::Settings.name()));
    let weak = Rc::downgrade(&navigation);
    let open_settings = gio::ActionEntry::builder("settings")
        .activate(move |_: &gtk::ApplicationWindow, _, _| {
            if let Some(navigation) = weak.upgrade() {
                navigation.go(Page::Settings);
            }
        })
        .build();
    let weak = Rc::downgrade(&navigation);
    let open_import = gio::ActionEntry::builder("import-shotwell")
        .activate(move |_: &gtk::ApplicationWindow, _, _| {
            if let Some(navigation) = weak.upgrade() {
                navigation.go(Page::Import);
            }
        })
        .build();
    let weak = Rc::downgrade(&navigation);
    let import_folder = gio::ActionEntry::builder("import-folder")
        .activate(move |_: &gtk::ApplicationWindow, _, _| {
            if let Some(navigation) = weak.upgrade() {
                navigation.import_folder(None);
            }
        })
        .build();
    // The folder to import given, as a removable drive's row may give it.
    let weak = Rc::downgrade(&navigation);
    let import_from = gio::ActionEntry::builder("import-from")
        .parameter_type(Some(glib::VariantTy::STRING))
        .activate(move |_: &gtk::ApplicationWindow, _, folder| {
            if let (Some(navigation), Some(folder)) = (
                weak.upgrade(),
                folder.and_then(|folder| folder.get::<String>()),
            ) {
                navigation.import_folder(Some(PathBuf::from(folder)));
            }
        })
        .build();
    window.add_action_entries([open_settings, open_import, import_folder, import_from]);
    let weak = Rc::downgrade(&navigation);
    import.connect_show_photos(move || {
        if let Some(navigation) = weak.upgrade() {
            navigation.go_top(Page::Photos);
        }
    });
    let weak = Rc::downgrade(&navigation);
    folder_import.connect_show_imported(move || {
        if let Some(navigation) = weak.upgrade() {
            navigation.go_top(Page::RecentlyImported);
        }
    });
    let mut timelines = vec![view.clone(), navigation.collection.timeline.clone()];
    if let (Some(context), Some(pages)) = (&context, &pages) {
        let person = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        person.append(&pages.person.widget);
        pages.person.widget.set_hexpand(true);
        stack.add_named(&pages.overview.widget, Some(Page::People.name()));
        stack.add_named(&person, Some("person"));
        stack.add_named(&pages.group.widget, Some(Page::Group(GroupId(0)).name()));
        follow_selection(&pages.person.timeline, &person, &navigation);
        open_on_activation(&pages.person.timeline, Rc::downgrade(&navigation));
        timelines.push(pages.person.timeline.clone());

        // A face opens its photo in the faces mode, among the photos of
        // the faces around it.
        let weak = Rc::downgrade(&navigation);
        let all = Rc::clone(&items);
        context.set_open_photos(move |ids, item| {
            let Some(navigation) = weak.upgrade() else {
                return;
            };
            let all = all.borrow();
            let by_id: HashMap<ItemId, &TimelineItem> =
                all.iter().map(|item| (item.id, item)).collect();
            let photos: Vec<TimelineItem> = ids
                .iter()
                .filter_map(|id| by_id.get(id).map(|item| (*item).clone()))
                .collect();
            drop(by_id);
            drop(all);
            if let Some(index) = photos.iter().position(|photo| photo.id == item) {
                navigation.open(photos, index, None, true);
            }
        });

        let weak = Rc::downgrade(&navigation);
        context.set_navigate(move |page| {
            if let Some(navigation) = weak.upgrade() {
                navigation.go(page);
            }
        });
        watch_people(&navigation, context, pages, &settings);
    }

    open_on_activation(&view, Rc::downgrade(&navigation));
    let weak = Rc::downgrade(&navigation);
    header.back.connect_clicked(move |_| {
        if let Some(navigation) = weak.upgrade() {
            navigation.back();
        }
    });
    let weak = Rc::downgrade(&navigation);
    viewer.connect_back(move || {
        if let Some(navigation) = weak.upgrade() {
            navigation.back();
        }
    });
    let weak = Rc::downgrade(&navigation);
    viewer.connect_change_date(move |item| {
        if let Some(navigation) = weak.upgrade() {
            navigation.change_dates(vec![item]);
        }
    });
    let weak = Rc::downgrade(&navigation);
    viewer.connect_export(move |item| {
        if let Some(navigation) = weak.upgrade() {
            navigation.export(vec![item]);
        }
    });
    let weak = Rc::downgrade(&navigation);
    viewer.connect_closing(move || {
        if let Some(navigation) = weak.upgrade() {
            navigation.viewer_closing();
        }
    });
    // Esc clears the selection, else goes back, after whatever has focus:
    // a popover, a dialog or an entry takes it first.
    let weak = Rc::downgrade(&navigation);
    let shortcuts = gtk::ShortcutController::new();
    shortcuts.add_shortcut(gtk::Shortcut::new(
        gtk::ShortcutTrigger::parse_string("Escape"),
        Some(gtk::CallbackAction::new(move |_, _| {
            if let Some(navigation) = weak.upgrade()
                && !navigation.clear_selection()
            {
                navigation.back();
            }
            glib::Propagation::Stop
        })),
    ));
    // Ctrl+Shift+D changes the date, and Ctrl+Shift+E exports, the
    // picture the viewer shows, else the selection.
    for action in [Action::ChangeDate, Action::Export] {
        let weak = Rc::downgrade(&navigation);
        shortcuts.add_shortcut(gtk::Shortcut::new(
            action.accel().and_then(gtk::ShortcutTrigger::parse_string),
            Some(gtk::CallbackAction::new(move |_, _| {
                let Some(navigation) = weak.upgrade() else {
                    return glib::Propagation::Proceed;
                };
                if let Some(item) = navigation
                    .viewer
                    .current()
                    .filter(|_| navigation.viewer.is_open())
                {
                    match action {
                        Action::Export => navigation.export(vec![item]),
                        _ => navigation.change_dates(vec![item]),
                    }
                    glib::Propagation::Stop
                } else if navigation.selection.activate(action) {
                    glib::Propagation::Stop
                } else {
                    glib::Propagation::Proceed
                }
            })),
        ));
    }
    window.add_controller(shortcuts);
    // Ctrl+A selects every picture of the timeline shown. It comes before
    // whatever has focus, as the sidebar's list would take it, except for
    // a text field, where it selects the text.
    let weak = Rc::downgrade(&navigation);
    let select_all = gtk::ShortcutController::new();
    select_all.set_propagation_phase(gtk::PropagationPhase::Capture);
    select_all.add_shortcut(gtk::Shortcut::new(
        gtk::ShortcutTrigger::parse_string("<Control>a"),
        Some(gtk::CallbackAction::new(move |window, _| {
            match weak.upgrade() {
                Some(navigation)
                    if !typing(window) && navigation.selection.activate(Action::SelectAll) =>
                {
                    glib::Propagation::Stop
                }
                _ => glib::Propagation::Proceed,
            }
        })),
    ));
    window.add_controller(select_all);
    // Ctrl+D adds the selection, or the picture viewed, to the favourites,
    // or removes it once all of it is: GNOME's shortcut to bookmark.
    let weak = Rc::downgrade(&navigation);
    let favourite = gtk::ShortcutController::new();
    favourite.set_propagation_phase(gtk::PropagationPhase::Capture);
    favourite.add_shortcut(gtk::Shortcut::new(
        gtk::ShortcutTrigger::parse_string("<Control>d"),
        Some(gtk::CallbackAction::new(move |window, _| {
            let Some(navigation) = weak.upgrade().filter(|_| !typing(window)) else {
                return glib::Propagation::Proceed;
            };
            let done = if navigation.viewer.is_open() {
                navigation.viewer.toggle_favourite()
            } else {
                navigation.selection.activate(Action::AddFavourite)
                    || navigation.selection.activate(Action::RemoveFavourite)
            };
            if done {
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        })),
    ));
    window.add_controller(favourite);
    // Delete moves the selection, or the picture viewed, to the Trash; in
    // the Trash, it deletes them for good, once confirmed.
    let weak = Rc::downgrade(&navigation);
    let delete = gtk::ShortcutController::new();
    delete.set_propagation_phase(gtk::PropagationPhase::Capture);
    delete.add_shortcut(gtk::Shortcut::new(
        gtk::ShortcutTrigger::parse_string("Delete"),
        Some(gtk::CallbackAction::new(move |window, _| {
            let Some(navigation) = weak.upgrade().filter(|_| !typing(window)) else {
                return glib::Propagation::Proceed;
            };
            let done = if navigation.viewer.is_open() {
                navigation.delete_shown()
            } else {
                navigation.selection.activate(Action::MoveToTrash)
                    || navigation.selection.activate(Action::DeleteForGood)
            };
            if done {
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        })),
    ));
    window.add_controller(delete);
    // Ctrl+Z undoes the last change, and Ctrl+Shift+Z redoes the last one
    // undone, except in a text field, which undoes its own typing.
    let history_keys = gtk::ShortcutController::new();
    history_keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    for (trigger, direction) in [
        ("<Control>z", Direction::Undo),
        ("<Control><Shift>z", Direction::Redo),
    ] {
        let weak = Rc::downgrade(&navigation);
        history_keys.add_shortcut(gtk::Shortcut::new(
            gtk::ShortcutTrigger::parse_string(trigger),
            Some(gtk::CallbackAction::new(move |window, _| {
                match weak.upgrade().filter(|_| !typing(window)) {
                    Some(navigation) => {
                        navigation.undo_or_redo(direction);
                        glib::Propagation::Stop
                    }
                    None => glib::Propagation::Proceed,
                }
            })),
        ));
    }
    window.add_controller(history_keys);
    let weak = Rc::downgrade(&navigation);
    sidebar.connect_activated(move |destination| {
        if let Some(navigation) = weak.upgrade() {
            match destination {
                Destination::Photos => navigation.go_top(Page::Photos),
                Destination::Favourites => navigation.go_top(Page::Favourites),
                Destination::RecentlyImported => navigation.go_top(Page::RecentlyImported),
                Destination::NoDate => navigation.go_top(Page::NoDate),
                Destination::Trash => navigation.go_top(Page::Trash),
                Destination::Album(album) => navigation.go_top(Page::Album(album)),
                Destination::NewAlbum => navigation.new_album(),
                Destination::People => navigation.go_top(Page::People),
            }
        }
    });
    for view in &timelines {
        view.set_style(DEFAULT_STYLE);
    }
    for (style, button) in &header.styles {
        let timelines = timelines.clone();
        let style = *style;
        button.connect_toggled(move |button| {
            if button.is_active() {
                for view in &timelines {
                    view.set_style(style);
                }
            }
        });
    }
    header.tile_size.connect_value_changed(move |scale| {
        for view in &timelines {
            view.set_tile_size(scale.value() as f32);
        }
    });
    let sidebar_widget = sidebar.widget.clone();
    header.sidebar_toggle.connect_toggled(move |toggle| {
        sidebar_widget.set_visible(toggle.is_active());
    });
    // The window owns the navigation; the widgets' handlers refer to it
    // weakly.
    let weak = Rc::downgrade(&navigation);
    let owned = RefCell::new(Some(navigation));
    window.connect_destroy(move |_| {
        owned.take();
    });

    // The timeline arrives from the source's own threads; the window is
    // up meanwhile. It arrives again whenever it changes. A library with
    // no item, not even in the Trash, opens the Shotwell import, which
    // says what it found or where it looked.
    glib::spawn_future_local(async move {
        let mut first = true;
        loop {
            let timeline = match source.timeline().await {
                Ok(timeline) => timeline,
                Err(error) => {
                    let message = gtk::Label::new(Some(&error));
                    message.set_wrap(true);
                    message.set_margin_top(top_inset as i32);
                    scroller.set_child(Some(&message));
                    scrubber.set_visible(false);
                    break;
                }
            };
            let count = timeline.len();
            items.replace(timeline);
            // The other pages take their pictures from the timeline: they
            // follow it.
            if let Some(navigation) = weak.upgrade() {
                if navigation.current.get().is_people() {
                    navigation.refresh();
                }
                navigation.timeline_changed();
            }
            glister_profiler::profile_mark!(origin, "timeline: {count} items received");
            if std::mem::take(&mut first) && count == 0 {
                let (first_run, import, source) =
                    (weak.clone(), Rc::clone(&import), Rc::clone(&source));
                glib::spawn_future_local(async move {
                    // An unreadable library said so on the timeline.
                    if source.is_empty().await != Ok(true) {
                        return;
                    }
                    import.search().await;
                    if let Some(navigation) = first_run.upgrade()
                        && navigation.current.get() == Page::Photos
                    {
                        navigation.go(Page::Import);
                    }
                });
            }
        }
    });
    window
}

/// Reads whether People is on, then follows People's changes: the scan's
/// progress, and the data shown.
fn watch_people(
    navigation: &Rc<Navigation>,
    context: &Rc<PeopleContext>,
    pages: &Rc<PeoplePages>,
    settings: &Rc<SettingsPage>,
) {
    let navigation = Rc::downgrade(navigation);
    let (context, pages, settings) = (Rc::clone(context), Rc::clone(pages), Rc::clone(settings));
    glib::spawn_future_local(async move {
        let on = match context.source.enabled().await {
            Ok(on) => on,
            Err(error) => {
                context.notifications.show(&error);
                false
            }
        };
        settings.set_enabled(on);
        settings.set_status(&context);
        if let Some(navigation) = navigation.upgrade() {
            navigation.set_enabled(on);
        }
        loop {
            context.source.changed().await;
            pages.show_status();
            settings.set_status(&context);
            if let Some(navigation) = navigation.upgrade() {
                navigation.refresh();
            } else {
                break;
            }
            glib::timeout_future(PEOPLE_READ_PAUSE).await;
        }
    });
}
