// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The main window: the sidebar and the page shown, with the frosted
//! header and notes floating over their top and bottom. The pages are the
//! timeline, the events and each event's photos, Favourites, Recently
//! imported, No date, Hidden, the Trash, the albums and the tags, People and
//! its people and groups, and the Shotwell import, which an empty library
//! opens. The viewer opens over them, from a timeline or a face; Settings
//! opens in a window of its own.
//!
//! Going back is one path, for Esc and the back buttons alike: out of the
//! viewer's faces mode, out of the viewer, then to the previous page. On a
//! page reached from the sidebar, there is nowhere to go back to. Popovers
//! and dialogs take Esc first, to close themselves; then a selection takes
//! it, to clear itself. "Export…" ([`crate::export_dialog`]) is a frosted
//! panel over all of it: while it shows, Esc closes it and the window's
//! other shortcuts wait.
//!
//! The timeline shown (Photos, Favourites, an album, or a person's photos)
//! has the window's selection actions ([`SelectionActions`]): in the header
//! while something is selected, and in the menu of a secondary click on a
//! picture. "Change date…" and the favourite's heart also work on
//! the picture the viewer shows, from its header, Ctrl+Shift+D or Ctrl+D,
//! and "Set place…" from Ctrl+Shift+P.
//! "Add tag…" (Ctrl+T) also tags the picture the viewer shows.
//! The selection, or the picture viewed, can be shared: dragged out,
//! copied (Ctrl+C), sent by email, opened with another application or set
//! as wallpaper ([`crate::share`], `share` here). "Replace with…", in a
//! single photo's menu, replaces its file (`replace` here).
//! The window stores what they change, favourites, albums, tags and the Trash,
//! through the source, then shows the change everywhere without reading
//! the timeline again. Delete moves the selection, or the picture viewed,
//! to the Trash at once; in the Trash, it deletes for good, once
//! confirmed, as GNOME Files does.
//!
//! Heavy pictures and Heavy videos list the photos and the videos worth
//! shrinking, largest first; "Shrink…" makes the selected ones smaller
//! there, once confirmed in the window's card (`heavy` here).
//!
//! "Show pictures nearby", in a located picture's menu, opens a page of
//! those taken near it, the distance a slider at the header's right
//! (`nearby` here).
//!
//! Map shows where the timeline's pictures were taken; a marker whose
//! pictures no closer zoom separates opens them as a page (`map` here).
//!
//! "Hide" in the pictures' menu takes them off the timeline and the views
//! made from it ([`crate::collection_page`]) into Hidden, where "Unhide"
//! brings them back; search, albums and tags still show them.
//!
//! Events ([`crate::events_page`]) lists every event; a card opens its
//! photos, whose page renames the event ("Rename…") and whose pictures'
//! menu makes one of them its cover ("Set as event cover") or moves them
//! to a new event ("Move to new event"), the rest staying. Cards selected
//! with Ctrl or Shift are merged by the header's "Merge". The events are
//! read again whenever the timeline changes: hiding, trashing or dating
//! items changes their counts and covers.
//!
//! Ctrl+Z undoes the last change to favourites, hidden items, events,
//! albums, tags, the Trash or dates, and Ctrl+Shift+Z redoes it
//! ([`crate::undo`]); the note after such a change offers to undo it.
//!
//! The header's search field (Ctrl+F) shows what it finds as a page of its
//! own, among the timeline's items, in place of the page shown, which back
//! or an empty field returns to; Esc in the field empties it, then closes
//! it if it was opened from its button, else does what Esc does elsewhere.
//! "Save as smart album…" saves its query as an album, which shows what the
//! query finds each time it opens.
//!
//! F5 plays a slideshow full screen: of the selection, or of the whole
//! timeline shown (Photos, an album, Favourites, a person's photos) from
//! the picture selected if any; in the viewer, of the items it goes
//! through, from the one it shows. The Trash's items never play.
//!
//! Every shortcut is a row of [`crate::shortcuts`]' table, which the
//! window's "Keyboard Shortcuts" (Ctrl+?, and the main menu) lists.

use std::{
    cell::{Cell, RefCell},
    cmp::Reverse,
    collections::{HashMap, HashSet},
    path::PathBuf,
    rc::{Rc, Weak},
    time::{Duration, Instant},
};

use gtk::{gdk, gio, glib, prelude::*};

mod changed;
mod duplicates;
mod heavy;
mod map;
mod missing;
mod nearby;
mod on_this_day;
mod replace;
mod share;
mod video_edits;

#[cfg(test)]
pub(crate) use heavy::shrink_estimate;
#[cfg(test)]
pub(crate) use video_edits::confirmation_text as video_confirmation;

use crate::{
    albums,
    collection_page::{Collection, CollectionPage, SUGGESTIONS_OFF},
    date_dialog,
    device_source::{Device, DeviceId, DeviceSource},
    duplicates_page::DuplicatesPage,
    events_page::{EventsPage, event_title},
    export_dialog::{self, ExportPanel},
    folder_import_page::{self, FolderImportPage, Then},
    format, frame_profile,
    glass::{GlassFrame, Pane},
    header::{DEFAULT_STYLE, HEADER_HEIGHT, Header, set_view_controls},
    header_actions::{self, HeaderActions},
    hover_preview::{HoverPreview, Play},
    import_page::{ImportPage, counted},
    name_chooser::{self, Choice},
    notifications::{Job, NOTE_RADIUS, Notifications, Report},
    people_pages::{FaceGrid, PeopleContext, PeoplePages},
    people_source::{GroupId, PeopleSource, PersonId},
    photo_map::{PhotoMap, Spot},
    place_dialog, print,
    scrubber::YearScrubber,
    search_field::SearchField,
    selection_actions::{self, Action, Selected, SelectionActions},
    settings_window::{SettingsWindow, Tab},
    share::{Desktop, Share, Sharing},
    shortcuts::{self, Command, Scope},
    sidebar::{Destination, DropPlace, Folder, RowChoice, Sidebar},
    source::{
        Album, AlbumId, Colours, Crop, DeletedTag, Event, EventId, GridLabels, HeavyKind,
        ImportFrom, ItemId, LibraryChange, LibrarySource, LocalFuture, MediaKind, PlaceMap,
        Position, StoredEye, Tag, TagId, TimelineItem, Turn, VideoEdit,
    },
    timeline_view::TimelineView,
    trash,
    undo::{Direction, Entry, EntryId, History, Step, Taken, Writes},
    video_player,
    viewer::{Opening, Viewer},
    window_card::{self, WindowCard},
};

/// Space between the header and the first row beneath it.
pub(crate) const HEADER_CLEARANCE: f32 = 8.0;

/// The date bubble's corner radius, as its CSS draws it.
const BUBBLE_RADIUS: f32 = 8.0;

const DEFAULT_WIDTH: i32 = 1400;
const DEFAULT_HEIGHT: i32 = 900;

/// After People changed, how long before it is read again: a scan's
/// batches then cost one read each.
pub(crate) const PEOPLE_READ_PAUSE: Duration = Duration::from_millis(500);

/// What the window shows.
/// An edit of a photo the Edit card asks for.
#[derive(Clone, Debug, PartialEq)]
enum Edit {
    Colours(Colours),
    /// Straightens and crops.
    Crop(Crop),
    /// Fixes red eyes: the photo's fixes, all of them.
    RedEyes(Vec<StoredEye>),
    /// Clears every edit.
    Revert,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Photos,
    /// Every event, as cards.
    Events,
    /// An event's photos.
    Event(EventId),
    /// Where the pictures were taken.
    Map,
    /// The pictures of a marker of the map no closer zoom separates,
    /// known by the first of them.
    Spot(ItemId),
    Favourites,
    /// Every video, as the timeline.
    Videos,
    /// The items captured on today's month and day in earlier years.
    OnThisDay,
    RecentlyImported,
    NoDate,
    /// Heavy pictures: the photos worth shrinking, largest first.
    HeavyPictures,
    /// Heavy videos: the videos worth re-encoding, largest first.
    HeavyVideos,
    /// Missing files: the items whose original is missing.
    Missing,
    /// The groups of copies of one picture.
    Duplicates,
    /// The items the user hid.
    Hidden,
    Trash,
    Album(AlbumId),
    Tag(TagId),
    /// The photos that look like the tag's.
    TagSuggestions(TagId),
    /// What the header's search finds.
    Search,
    /// The items taken near the item.
    Nearby(ItemId),
    People,
    Person(PersonId),
    Group(GroupId),
    Import,
    FolderImport,
    /// The import page, from a device.
    DeviceImport(DeviceId),
}

impl Page {
    fn name(self) -> &'static str {
        match self {
            Page::Photos => "photos",
            Page::Events => "events",
            Page::Map => "map",
            Page::Event(_)
            | Page::Favourites
            | Page::Videos
            | Page::OnThisDay
            | Page::RecentlyImported
            | Page::NoDate
            | Page::HeavyPictures
            | Page::HeavyVideos
            | Page::Missing
            | Page::Hidden
            | Page::Trash
            | Page::Album(_)
            | Page::Tag(_)
            | Page::TagSuggestions(_)
            | Page::Search
            | Page::Nearby(_)
            | Page::Spot(_) => "collection",
            Page::People => "people",
            Page::Person(_) => "person",
            Page::Group(_) => "group",
            Page::Duplicates => "duplicates",
            Page::Import => "import",
            Page::FolderImport | Page::DeviceImport(_) => "folder-import",
        }
    }

    /// The heavy items this page lists, if it lists any.
    fn heavy_kind(self) -> Option<HeavyKind> {
        match self {
            Page::HeavyPictures => Some(HeavyKind::Pictures),
            Page::HeavyVideos => Some(HeavyKind::Videos),
            _ => None,
        }
    }

    fn is_people(self) -> bool {
        matches!(self, Page::People | Page::Person(_) | Page::Group(_))
    }

    /// The collection this page shows, if it shows one.
    fn collection(self) -> Option<Collection> {
        match self {
            Page::Event(event) => Some(Collection::Event(event)),
            Page::Favourites => Some(Collection::Favourites),
            Page::Videos => Some(Collection::Videos),
            Page::OnThisDay => Some(Collection::OnThisDay),
            Page::RecentlyImported => Some(Collection::RecentlyImported),
            Page::NoDate => Some(Collection::NoDate),
            Page::HeavyPictures => Some(Collection::HeavyPictures),
            Page::HeavyVideos => Some(Collection::HeavyVideos),
            Page::Missing => Some(Collection::Missing),
            Page::Hidden => Some(Collection::Hidden),
            Page::Trash => Some(Collection::Trash),
            Page::Album(album) => Some(Collection::Album(album)),
            Page::Tag(tag) => Some(Collection::Tag(tag)),
            Page::TagSuggestions(tag) => Some(Collection::TagSuggestions(tag)),
            Page::Search => Some(Collection::Search),
            Page::Nearby(item) => Some(Collection::Nearby(item)),
            Page::Spot(item) => Some(Collection::Spot(item)),
            _ => None,
        }
    }

    /// The sidebar's row for this page, if it has one.
    fn destination(self) -> Option<Destination> {
        match self {
            Page::Photos => Some(Destination::Photos),
            Page::Events | Page::Event(_) => Some(Destination::Events),
            Page::Map | Page::Spot(_) => Some(Destination::Map),
            Page::Favourites => Some(Destination::Favourites),
            Page::Videos => Some(Destination::Videos),
            Page::OnThisDay => Some(Destination::OnThisDay),
            Page::RecentlyImported => Some(Destination::RecentlyImported),
            Page::NoDate => Some(Destination::NoDate),
            Page::HeavyPictures => Some(Destination::HeavyPictures),
            Page::HeavyVideos => Some(Destination::HeavyVideos),
            Page::Missing => Some(Destination::Missing),
            Page::Duplicates => Some(Destination::Duplicates),
            Page::Hidden => Some(Destination::Hidden),
            Page::Trash => Some(Destination::Trash),
            Page::Album(album) => Some(Destination::Album(album)),
            Page::Tag(tag) | Page::TagSuggestions(tag) => Some(Destination::Tag(tag)),
            Page::FolderImport => Some(Destination::FolderImport),
            Page::Import | Page::Search | Page::Nearby(_) => None,
            Page::DeviceImport(device) => Some(Destination::Device(device)),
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
    /// The thumbnail style switch and the options after it, shown with a
    /// timeline.
    style_switch: gtk::Box,
    sidebar: Rc<Sidebar>,
    people: Option<Rc<PeoplePages>>,
    import: Rc<ImportPage>,
    folder_import: Rc<FolderImportPage>,
    duplicates: Rc<DuplicatesPage>,
    /// Kept for the window's life: its Library section runs the moves.
    settings: RefCell<Option<Rc<SettingsWindow>>>,
    /// The page the import page shows as: from a folder or a device.
    folder_import_as: Cell<Page>,
    /// The devices connected, if followed, and as last listed.
    devices: Option<Rc<dyn DeviceSource>>,
    listed_devices: RefCell<Vec<Device>>,
    viewer: Rc<Viewer>,
    /// The video playing in a timeline's tile under the pointer.
    preview: Rc<HoverPreview>,
    /// The Photos timeline.
    photos: TimelineView,
    /// The timeline's items, which the other pages take theirs from.
    items: Rc<RefCell<Vec<TimelineItem>>>,
    /// The items in the Trash, in the timeline's order.
    trash: RefCell<Vec<TimelineItem>>,
    /// The latest reading of what emptying the Trash frees: an earlier one
    /// answering late is dropped.
    trash_size_reading: Cell<u64>,
    /// The items whose original was missing when last looked for.
    missing: RefCell<HashSet<ItemId>>,
    /// The photos and the videos worth shrinking, largest first, as last
    /// read.
    heavy: RefCell<heavy::HeavyLists>,
    /// The shrinking under way, in the notifications: one job at a time.
    shrinking: RefCell<Option<Rc<Job>>>,
    /// The items captured on this day in earlier years, as last read.
    on_this_day: RefCell<HashSet<ItemId>>,
    /// Favourites, the Trash, an event, an album or a tag.
    collection: CollectionPage,
    /// Every event, as cards.
    events_page: Rc<EventsPage>,
    /// Every event listed, as last read.
    events: RefCell<Vec<Event>>,
    /// Where the pictures were taken.
    photo_map: Rc<PhotoMap>,
    /// The pictures of the marker last opened, for its page.
    spot: RefCell<Spot>,
    /// Every album, by name, as last read.
    albums: RefCell<Vec<Album>>,
    /// Every tag, as a tree, as last read.
    tags: RefCell<Vec<Tag>>,
    /// The header's search field, and the field itself.
    search_field: SearchField,
    search: gtk::SearchEntry,
    /// The query whose results the search's page shows, if any.
    searched: RefCell<String>,
    selection: SelectionActions,
    /// The window's header, which the viewer's replaces while open.
    header: gtk::Widget,
    /// The header's main menu and sidebar toggle, for F10 and F9.
    main_menu: gtk::MenuButton,
    sidebar_toggle: gtk::ToggleButton,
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
    /// How "Change date…" opens: as last used.
    date_mode: Rc<Cell<date_dialog::Mode>>,
    /// The frosted card in the middle of the window, over everything
    /// else in it, which "Export…" and "Shrink…" show in.
    card: Rc<WindowCard>,
    /// "Export…", with the size, quality and folder it last used.
    export_panel: Rc<ExportPanel>,
    /// Whether exports, e-mail and "Open with…" leave without the
    /// location, as Settings say; on until read.
    remove_location: Cell<bool>,
    /// Whether exported copies carry no metadata, as Settings say; off
    /// until read.
    remove_all_metadata: Cell<bool>,
    /// Fit or fill, the print settings and the page setup last printed.
    print_choices: Rc<print::Choices>,
    /// The changes Ctrl+Z undoes and Ctrl+Shift+Z redoes.
    undo_history: RefCell<History>,
    /// Where "Set place…" last set a place, while the window lives: the
    /// next one opens its map there when the selection has no place.
    last_place: Cell<Option<Position>>,
    /// Those changes, and undo and redo, one at a time in the order asked.
    writes: Rc<Writes>,
    /// What sharing, and replacing a photo's file, ask of the desktop.
    desktop: Rc<dyn Desktop>,
    /// Where copies made without location wait for their reader.
    copies: PathBuf,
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
    /// if any, as `opening` says.
    fn open(
        self: &Rc<Self>,
        items: Vec<TimelineItem>,
        index: usize,
        origin: Option<&TimelineView>,
        opening: Opening,
    ) {
        if !self.viewer.is_open() {
            let focus = self.content.root().and_then(|root| root.focus());
            self.return_focus
                .replace(focus.map(|widget| widget.downgrade()));
        }
        self.preview.stop();
        self.content.set_can_focus(false);
        self.header.set_visible(false);
        self.viewer
            .allow_slideshow(self.current.get() != Page::Trash);
        self.viewer.allow_sharing(self.current.get() != Page::Trash);
        self.viewer.allow_adding(self.current.get() != Page::Trash);
        self.viewer
            .allow_rotating(self.current.get() != Page::Trash);
        self.viewer.open(items, index, origin, opening);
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
        // The query lives while its results can be gone back to.
        if page != Page::Search && !self.history.borrow().contains(&Page::Search) {
            self.searched.take();
            if !self.search.text().is_empty() {
                self.search_field.close();
            }
        }
        self.back.set_visible(!self.history.borrow().is_empty());
        let mut style = page == Page::Photos || page.collection().is_some();
        let collection = self.collection_of(page);
        let mut actions = Vec::new();
        // A person's Photos/Faces switch comes first, then the thumbnail
        // controls, the most permanent, next to the menu. With faces, the
        // size alone shows: it sizes the faces.
        let mut controls: Vec<gtk::Widget> = Vec::new();
        let title = match (page, &self.people) {
            (Page::Photos, _) => "Photos".to_owned(),
            (Page::Events, _) => {
                actions = self.events_page.header_items();
                "Events".to_owned()
            }
            (
                Page::Event(_)
                | Page::Favourites
                | Page::Videos
                | Page::OnThisDay
                | Page::RecentlyImported
                | Page::NoDate
                | Page::HeavyPictures
                | Page::HeavyVideos
                | Page::Missing
                | Page::Hidden
                | Page::Trash
                | Page::Album(_)
                | Page::Tag(_)
                | Page::TagSuggestions(_)
                | Page::Search
                | Page::Nearby(_)
                | Page::Spot(_),
                _,
            ) => self.collection_title(page),
            (Page::Map, _) => "Map".to_owned(),
            (Page::Duplicates, _) => {
                actions = self.duplicates.header_items();
                "Duplicates".to_owned()
            }
            (Page::Import, _) => {
                actions = self.import.header_items();
                self.import.opened();
                "Import from Shotwell".to_owned()
            }
            (Page::FolderImport | Page::DeviceImport(_), _) => {
                actions = self.folder_import.header_items();
                self.folder_import.title()
            }
            (_, Some(people)) => {
                people.open(page);
                match page {
                    Page::Person(_) => {
                        actions = people.person.header_items(self.selection.header_items());
                        controls.push(people.person.view_switch());
                        controls.push(self.timeline_controls.clone().upcast());
                        style = !people.person.showing_faces();
                    }
                    Page::Group(_) => {
                        actions = people.group.header_items();
                        controls.push(self.timeline_controls.clone().upcast());
                    }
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
        if let Some(collection) = collection {
            self.collection.open(collection);
            actions = self.collection.header_items(self.selection.header_items());
            controls.extend(self.collection.view_controls());
            controls.push(self.timeline_controls.clone().upcast());
        }
        self.actions.set_items(actions);
        set_view_controls(&self.view_controls, &controls);
        self.title.set_label(&title);
        self.style_switch.set_visible(style);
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
            Page::Event(event) => self
                .event(event)
                .map(|event| event_title(&event))
                .unwrap_or_default(),
            Page::Album(album) => self.album_name(album).unwrap_or_default(),
            Page::Tag(tag) => self.tag_name(tag).unwrap_or_default(),
            Page::TagSuggestions(tag) => {
                format!("Suggested for “{}”", self.tag_name(tag).unwrap_or_default())
            }
            Page::Trash => "Trash".to_owned(),
            Page::RecentlyImported => "Recently imported".to_owned(),
            Page::NoDate => "No date".to_owned(),
            Page::OnThisDay => "On this day".to_owned(),
            Page::Search => "Search".to_owned(),
            // Named after its picture's place once read.
            Page::Nearby(_) => "Nearby".to_owned(),
            Page::Spot(_) => self.spot_items().1,
            Page::HeavyPictures => "Heavy pictures".to_owned(),
            Page::HeavyVideos => "Heavy videos".to_owned(),
            Page::Missing => "Missing files".to_owned(),
            Page::Hidden => "Hidden".to_owned(),
            Page::Videos => "Videos".to_owned(),
            _ => "Favourites".to_owned(),
        }
    }

    /// `event`, as last read, if listed.
    fn event(&self, event: EventId) -> Option<Event> {
        self.events
            .borrow()
            .iter()
            .find(|known| known.id == event)
            .cloned()
    }

    fn album(&self, album: AlbumId) -> Option<Album> {
        self.albums
            .borrow()
            .iter()
            .find(|known| known.id == album)
            .cloned()
    }

    fn album_name(&self, album: AlbumId) -> Option<String> {
        self.album(album).map(|known| known.name)
    }

    /// The search `album` saves, if it is a smart album.
    fn album_query(&self, album: AlbumId) -> Option<String> {
        self.album(album).and_then(|known| known.query)
    }

    /// The collection `page` shows, if it shows one: an album's is a smart
    /// album's when the album saves a search.
    fn collection_of(&self, page: Page) -> Option<Collection> {
        match page {
            Page::Album(album) if self.album_query(album).is_some() => {
                Some(Collection::SmartAlbum(album))
            }
            _ => page.collection(),
        }
    }

    /// Whether the page shown shows what a search finds: Search's, or a
    /// smart album's, which a change to names or tags may change.
    fn shows_search(&self) -> bool {
        matches!(
            self.collection_of(self.current.get()),
            Some(Collection::Search | Collection::SmartAlbum(_))
        )
    }

    fn tag_name(&self, tag: TagId) -> Option<String> {
        self.tags
            .borrow()
            .iter()
            .find(|known| known.id == tag)
            .map(|known| known.name.clone())
    }

    /// The names of the tags `tag` sits under, from the top: "Places ›
    /// France". `None` for a tag at the top.
    fn tag_parents(&self, tag: &Tag) -> Option<String> {
        let tags = self.tags.borrow();
        let mut names = Vec::new();
        let mut parent = tag.parent;
        // A tree has fewer levels than tags: a loop would end there.
        while let Some(id) = parent.filter(|_| names.len() < tags.len()) {
            let above = tags.iter().find(|known| known.id == id)?;
            names.push(above.name.as_str());
            parent = above.parent;
        }
        names.reverse();
        (!names.is_empty()).then(|| names.join(" › "))
    }

    /// Shows the pictures of the collection shown, if one is: those taken
    /// from the timeline's items (the favourites, the undated, every item
    /// by import), the Trash's, or the event's, the album's or the tag's,
    /// read again.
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
            Page::Favourites
            | Page::Videos
            | Page::RecentlyImported
            | Page::NoDate
            | Page::Hidden => {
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
            Page::Missing => {
                let items = self.missing_items();
                let count = items.len();
                self.collection.show(items);
                glister_profiler::profile!(
                    "missing files: {count} items shown in {:.2}ms",
                    started.elapsed().as_secs_f64() * 1000.0
                );
            }
            Page::HeavyPictures | Page::HeavyVideos => {
                let kind = page.heavy_kind().unwrap_or(HeavyKind::Pictures);
                let items = self.heavy_items(kind);
                let count = items.len();
                self.collection.show(items);
                glister_profiler::profile!(
                    "heavy {kind:?}: {count} items shown in {:.2}ms",
                    started.elapsed().as_secs_f64() * 1000.0
                );
            }
            Page::OnThisDay => {
                let items = self.on_this_day_items();
                let count = items.len();
                self.collection.show(items);
                glister_profiler::profile!(
                    "on this day: {count} items shown in {:.2}ms",
                    started.elapsed().as_secs_f64() * 1000.0
                );
            }
            Page::Event(event) => self.show_listed(page, self.source.event_items(event), started),
            Page::Album(album) => self.show_listed(page, self.source.album_items(album), started),
            Page::Tag(tag) => self.show_listed(page, self.source.tag_items(tag), started),
            Page::TagSuggestions(tag) => {
                self.show_listed(page, self.source.tag_suggestions(tag), started);
            }
            Page::Search => self.show_found(started),
            Page::Nearby(item) => self.show_nearby(item, started),
            Page::Map => self.show_map(started),
            Page::Spot(_) => self.show_spot(started),
            _ => {}
        }
    }

    /// The search field changed: what it finds shows in place of the page
    /// shown, to which an empty field, or back, returns.
    fn search_changed(self: &Rc<Self>) {
        let searching = self.current.get() == Page::Search;
        if !self.search.text().trim().is_empty() {
            if searching {
                self.refresh_collection();
            } else {
                self.go(Page::Search);
            }
        } else if searching {
            let previous = self.history.borrow_mut().pop().unwrap_or(Page::Photos);
            self.show(previous);
        }
    }

    /// Esc in the search field: it empties the field, then, once empty,
    /// closes it, or else does what Esc does elsewhere; the keys go back
    /// to the page.
    fn stop_search(self: &Rc<Self>) {
        if !self.search.text().is_empty() {
            self.search.set_text("");
            return;
        }
        if !self.search_field.close() {
            self.shortcut(Command::Back);
        }
        if let Some(view) = self.shown_timeline() {
            view.grab_focus();
        }
    }

    /// Shows what the search field's query finds, in the timeline's order,
    /// if it is still the query and its page is still shown. Another
    /// query's results start at the top; the same one's keep their place.
    fn show_found(self: &Rc<Self>, started: Instant) {
        let query = self.search.text().trim().to_owned();
        let found = self.source.search(query.clone());
        let navigation = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let result = found.await;
            let Some(navigation) = navigation.upgrade() else {
                return;
            };
            if navigation.current.get() != Page::Search || navigation.search.text().trim() != query
            {
                return;
            }
            let ids: HashSet<ItemId> = match result {
                Ok(ids) => ids.into_iter().collect(),
                Err(error) => {
                    navigation.notifications.show(&error);
                    return;
                }
            };
            let items: Vec<TimelineItem> = navigation
                .items
                .borrow()
                .iter()
                .filter(|item| ids.contains(&item.id))
                .cloned()
                .collect();
            let count = items.len();
            if navigation.searched.replace(query.clone()) != query {
                navigation.collection.start_over();
            }
            navigation.collection.show(items);
            glister_profiler::profile!(
                "search: {count} items shown in {:.2}ms",
                started.elapsed().as_secs_f64() * 1000.0
            );
            frame_profile::next_paint(
                &navigation.stack,
                started,
                format!("search: {count} items first painted"),
            );
        });
    }

    /// Shows the items `listed` gives, those of the collection `page`, in
    /// the timeline's order, or in theirs for ranked suggestions, if it is
    /// still shown.
    fn show_listed(
        self: &Rc<Self>,
        page: Page,
        listed: LocalFuture<Result<Vec<ItemId>, String>>,
        started: Instant,
    ) {
        let navigation = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let result = listed.await;
            let Some(navigation) = navigation.upgrade() else {
                return;
            };
            let ids = match result {
                Ok(ids) => ids,
                Err(error) => {
                    navigation.notifications.show(&error);
                    return;
                }
            };
            let Some(collection) = navigation
                .collection_of(page)
                .filter(|_| navigation.current.get() == page)
            else {
                return;
            };
            let timeline = navigation.items.borrow();
            let items: Vec<TimelineItem> = if let Collection::TagSuggestions(_) = collection {
                let by_id: HashMap<ItemId, &TimelineItem> =
                    timeline.iter().map(|item| (item.id, item)).collect();
                ids.iter()
                    .filter_map(|id| by_id.get(id).map(|item| (*item).clone()))
                    .collect()
            } else {
                let ids: HashSet<ItemId> = ids.into_iter().collect();
                timeline
                    .iter()
                    .filter(|item| ids.contains(&item.id))
                    .cloned()
                    .collect()
            };
            drop(timeline);
            let count = items.len();
            navigation.collection.show(items);
            glister_profiler::profile!(
                "{}: {count} items shown in {:.2}ms",
                collection.name(),
                started.elapsed().as_secs_f64() * 1000.0
            );
        });
    }

    /// Reads the events again, for their page, the sidebar and the titles;
    /// leaves the page of an event that is no longer listed.
    fn read_events(self: &Rc<Self>) -> LocalFuture<()> {
        let source = self.source.clone();
        let navigation = Rc::downgrade(self);
        Box::pin(async move {
            let result = source.events().await;
            let Some(navigation) = navigation.upgrade() else {
                return;
            };
            match result {
                Ok(events) => navigation.events_read(events),
                Err(error) => navigation.notifications.show(&error),
            }
        })
    }

    fn events_read(self: &Rc<Self>, events: Vec<Event>) {
        self.sidebar.set_events_count(events.len());
        let known: HashSet<EventId> = events.iter().map(|event| event.id).collect();
        self.events.replace(events.clone());
        self.events_page.show(events);
        self.pages_changed(|page| match page {
            Page::Event(event) => known.contains(event),
            _ => true,
        });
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
        self.pages_changed(|page| match page {
            Page::Album(album) => known.contains(album),
            _ => true,
        });
        // A search may find albums by name.
        if self.shows_search() {
            self.refresh_collection();
        }
    }

    /// Reads the tags again, for the sidebar, the titles and the counts;
    /// leaves the page of a tag that is gone.
    fn read_tags(self: &Rc<Self>) -> LocalFuture<()> {
        let source = self.source.clone();
        let navigation = Rc::downgrade(self);
        Box::pin(async move {
            let result = source.tags().await;
            let Some(navigation) = navigation.upgrade() else {
                return;
            };
            match result {
                Ok(tags) => navigation.tags_read(tags),
                Err(error) => navigation.notifications.show(&error),
            }
        })
    }

    fn tags_read(self: &Rc<Self>, tags: Vec<Tag>) {
        self.sidebar.set_tags(&tags);
        let known: HashSet<TagId> = tags.iter().map(|tag| tag.id).collect();
        self.tags.replace(tags);
        self.pages_changed(|page| match page {
            Page::Tag(tag) | Page::TagSuggestions(tag) => known.contains(tag),
            _ => true,
        });
    }

    /// The events, the albums or the tags were read again: the pages of
    /// those gone leave the way back, the page shown goes to Events, for an
    /// event's, or to Photos if it is one of them, or else shows its name
    /// again.
    fn pages_changed(self: &Rc<Self>, exists: impl Fn(&Page) -> bool) {
        self.history.borrow_mut().retain(&exists);
        let current = self.current.get();
        if !exists(&current) {
            self.go_top(match current {
                Page::Event(_) => Page::Events,
                _ => Page::Photos,
            });
            return;
        }
        if let Page::Event(_) | Page::Album(_) | Page::Tag(_) | Page::TagSuggestions(_) = current {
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

    /// Hides `ids`, or shows them again, then shows it everywhere.
    fn set_hidden(self: &Rc<Self>, ids: Vec<ItemId>, hidden: bool) {
        if ids.is_empty() {
            return;
        }
        let started = Instant::now();
        let change = LibraryChange::Hidden {
            items: ids.clone(),
            hidden,
        };
        // All of them show the change, even those that already had it.
        self.store(change, move |navigation, changed| {
            let count = ids.len();
            navigation.hidden_changed(&ids.into_iter().collect(), hidden);
            if !changed.is_empty() {
                let what = navigation.items_text(&changed);
                let what = if hidden {
                    format!("hid {what}")
                } else {
                    format!("unhid {what}")
                };
                // They may leave the page shown: a note says so, with Undo.
                navigation.record(
                    Entry {
                        what,
                        undo: Step::Change(LibraryChange::Hidden {
                            items: changed.clone(),
                            hidden: !hidden,
                        }),
                        redo: Step::Change(LibraryChange::Hidden {
                            items: changed.clone(),
                            hidden,
                        }),
                        items: changed,
                    },
                    true,
                );
            }
            glister_profiler::profile!(
                "hidden: {count} items {} in {:.2}ms",
                if hidden { "hidden" } else { "unhidden" },
                started.elapsed().as_secs_f64() * 1000.0
            );
        });
    }

    /// `ids` are now hidden, or no longer: they leave the timeline and the
    /// views made from it, or come back; Hidden and the counts follow.
    fn hidden_changed(self: &Rc<Self>, ids: &HashSet<ItemId>, hidden: bool) {
        for item in self
            .items
            .borrow_mut()
            .iter_mut()
            .chain(self.trash.borrow_mut().iter_mut())
        {
            if ids.contains(&item.id) {
                item.hidden = hidden;
            }
        }
        self.timeline_changed();
        // A person's photos are read again.
        self.refresh();
        self.update_selection();
    }

    /// Asks which album, or a new one, to add `items` to, in a chooser
    /// under `anchor`: the header's Add menu's, or the viewer's. Returns
    /// the chooser, open.
    fn choose_album(
        self: &Rc<Self>,
        items: Vec<TimelineItem>,
        anchor: &gtk::Widget,
    ) -> gtk::Popover {
        // A smart album takes nothing by hand.
        let entries = self
            .albums
            .borrow()
            .iter()
            .filter(|album| album.query.is_none())
            .map(|album| (album.id, album.name.clone()))
            .collect();
        let navigation = Rc::downgrade(self);
        name_chooser::choose(
            anchor,
            entries,
            "Album name, or one below",
            true,
            move |choice| {
                if let Some(navigation) = navigation.upgrade() {
                    navigation.add_to_album(choice, &items);
                }
            },
        )
    }

    /// Shows `report`, what an import for an album or a tag did, saying
    /// with `why` that none of its files was added or tagged: the import
    /// was asked for that, and its report must not read as if it was done.
    fn show_none_added(&self, mut report: Report, why: &str) {
        report.summary = format!("{} {why}", report.summary);
        self.notifications.show_result(&report, None);
    }

    /// Adds `ids` to `album`, as one action to undo, and says so: in
    /// `report`, what the import that brought them did, if one did.
    fn add_ids_to_album(self: &Rc<Self>, album: AlbumId, ids: Vec<ItemId>, report: Option<Report>) {
        let name = self.album_name(album);
        // The album was deleted while the import for it ran: what the
        // import did is still said.
        if let (None, Some(report)) = (&name, report.clone()) {
            self.show_none_added(report, "The album is gone: nothing was added to it.");
            return;
        }
        let name = name.unwrap_or_default();
        let change = LibraryChange::AddToAlbum { album, items: ids };
        self.store(change, move |navigation, added| {
            // A search may find the album by name; the album itself may
            // show, opened while an import for it ran.
            if navigation.shows_search() || navigation.current.get() == Page::Album(album) {
                navigation.refresh_collection();
            }
            if added.is_empty() {
                match report {
                    Some(report) => navigation
                        .show_none_added(report, &format!("Nothing was added to “{name}”.")),
                    None => navigation
                        .notifications
                        .show(&format!("Already in “{name}”.")),
                }
                return;
            }
            let what = format!(
                "added {} to “{name}”",
                navigation.added_text(&added, report.is_some())
            );
            navigation.record_reported(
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
                report,
            );
        });
    }

    fn add_to_album(self: &Rc<Self>, choice: Choice<AlbumId>, items: &[TimelineItem]) {
        let ids: Vec<ItemId> = items.iter().map(|item| item.id).collect();
        match choice {
            Choice::Existing(album) => self.add_ids_to_album(album, ids, None),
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
                                        query: None,
                                        folder: None,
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

    /// Asks which tag, or a new one, to give `items`, in a chooser under
    /// `anchor`: the header's Add menu's, or the viewer's, or its ⓘ
    /// button.
    /// Returns the chooser, open.
    fn choose_tag(self: &Rc<Self>, items: Vec<TimelineItem>, anchor: &gtk::Widget) -> gtk::Popover {
        let tags = self.tags.borrow().clone();
        let details = tags.iter().map(|tag| self.tag_parents(tag)).collect();
        let entries = tags.into_iter().map(|tag| (tag.id, tag.name)).collect();
        let navigation = Rc::downgrade(self);
        name_chooser::choose_with_details(
            anchor,
            entries,
            details,
            "Tag name, or one below",
            true,
            move |choice| {
                if let Some(navigation) = navigation.upgrade() {
                    navigation.add_tag(choice, &items);
                }
            },
        )
    }

    /// Gives `ids` the tag `tag`, as one action to undo, and says so: in
    /// `report`, what the import that brought them did, if one did.
    fn add_tag_to_ids(self: &Rc<Self>, tag: TagId, ids: Vec<ItemId>, report: Option<Report>) {
        let started = Instant::now();
        let name = self.tag_name(tag);
        // The tag was deleted while the import for it ran: what the import
        // did is still said.
        if let (None, Some(report)) = (&name, report.clone()) {
            self.show_none_added(report, "The tag is gone: nothing was tagged with it.");
            return;
        }
        let name = name.unwrap_or_default();
        let change = LibraryChange::AddTag { tag, items: ids };
        self.store(change, move |navigation, added| {
            navigation.tags_changed();
            if added.is_empty() {
                match report {
                    Some(report) => navigation
                        .show_none_added(report, &format!("Nothing was tagged with “{name}”.")),
                    None => navigation
                        .notifications
                        .show(&format!("Already tagged “{name}”.")),
                }
                return;
            }
            let what = format!(
                "tagged {} with “{name}”",
                navigation.added_text(&added, report.is_some())
            );
            glister_profiler::profile!(
                "tags: {} items tagged in {:.2}ms",
                added.len(),
                started.elapsed().as_secs_f64() * 1000.0
            );
            navigation.record_reported(
                Entry {
                    what,
                    undo: Step::Change(LibraryChange::RemoveTag {
                        tag,
                        items: added.clone(),
                    }),
                    redo: Step::Change(LibraryChange::AddTag {
                        tag,
                        items: added.clone(),
                    }),
                    items: added,
                },
                report,
            );
        });
    }

    fn add_tag(self: &Rc<Self>, choice: Choice<TagId>, items: &[TimelineItem]) {
        let started = Instant::now();
        let ids: Vec<ItemId> = items.iter().map(|item| item.id).collect();
        match choice {
            Choice::Existing(tag) => self.add_tag_to_ids(tag, ids, None),
            Choice::New(name) => {
                if refuse_typed_tag_name(&self.notifications, &name) {
                    return;
                }
                let what = albums::items_text(items);
                let source = self.source.clone();
                let navigation = Rc::downgrade(self);
                self.write(async move {
                    let result = source.create_tag(name.clone(), ids.clone()).await;
                    let Some(navigation) = navigation.upgrade() else {
                        return;
                    };
                    match result {
                        // A new tag is on all of them.
                        Ok(tag) => {
                            glister_profiler::profile!(
                                "tags: {} items tagged with a new tag in {:.2}ms",
                                ids.len(),
                                started.elapsed().as_secs_f64() * 1000.0
                            );
                            navigation.record(
                                Entry {
                                    what: format!("tagged {what} with the new tag “{name}”"),
                                    undo: Step::Change(LibraryChange::DeleteTag(tag)),
                                    redo: Step::Change(LibraryChange::RestoreTags(vec![
                                        DeletedTag {
                                            id: tag,
                                            parent: None,
                                            name,
                                            items: ids,
                                        },
                                    ])),
                                    items: Vec::new(),
                                },
                                true,
                            );
                            navigation.tags_changed();
                        }
                        Err(error) => navigation.notifications.show(&error),
                    }
                });
            }
        }
    }

    fn remove_tag(self: &Rc<Self>, tag: TagId, items: &[TimelineItem]) {
        let started = Instant::now();
        let ids: Vec<ItemId> = items.iter().map(|item| item.id).collect();
        let name = self.tag_name(tag).unwrap_or_default();
        let change = LibraryChange::RemoveTag { tag, items: ids };
        self.store(change, move |navigation, removed| {
            navigation.tags_changed();
            if removed.is_empty() {
                navigation
                    .notifications
                    .show(&format!("Already without “{name}”."));
                return;
            }
            glister_profiler::profile!(
                "tags: {} items untagged in {:.2}ms",
                removed.len(),
                started.elapsed().as_secs_f64() * 1000.0
            );
            let what = format!(
                "removed the tag “{name}” from {}",
                navigation.items_text(&removed)
            );
            navigation.record(
                Entry {
                    what,
                    undo: Step::Change(LibraryChange::AddTag {
                        tag,
                        items: removed.clone(),
                    }),
                    redo: Step::Change(LibraryChange::RemoveTag {
                        tag,
                        items: removed.clone(),
                    }),
                    items: removed,
                },
                true,
            );
        });
    }

    /// Asks for the tag shown's new name, from its Rename button.
    fn rename_tag(self: &Rc<Self>) {
        let Page::Tag(tag) = self.current.get() else {
            return;
        };
        let old = self.tag_name(tag).unwrap_or_default();
        let navigation = Rc::downgrade(self);
        albums::ask_name(
            &header_actions::anchor(&self.collection.rename),
            &old,
            "Tag name",
            "Rename",
            move |name| {
                if let Some(navigation) = navigation.upgrade() {
                    navigation.rename_tag_to(tag, name);
                }
            },
        );
    }

    /// Gives `tag` the `name` typed, unless it is its own or one a tag
    /// cannot take: one action to undo.
    fn rename_tag_to(self: &Rc<Self>, tag: TagId, name: String) {
        let Some(old) = self.tag_name(tag).filter(|old| *old != name) else {
            return;
        };
        if refuse_typed_tag_name(&self.notifications, &name) {
            return;
        }
        let change = LibraryChange::RenameTag {
            tag,
            name: name.clone(),
        };
        self.store(change, move |navigation, _| {
            // The sidebar and the title show it: no note.
            navigation.record(
                Entry {
                    what: format!("renamed the tag “{old}” to “{name}”"),
                    undo: Step::Change(LibraryChange::RenameTag { tag, name: old }),
                    redo: Step::Change(LibraryChange::RenameTag { tag, name }),
                    items: Vec::new(),
                },
                false,
            );
            navigation.tags_changed();
        });
    }

    /// Deletes `tag`, with the tags under it, once confirmed; their
    /// pictures stay. From the Delete button of its page, or from its row
    /// in the sidebar.
    fn delete_tag(self: &Rc<Self>, tag: TagId) {
        let Some(name) = self.tag_name(tag) else {
            return;
        };
        let parent = self.stack.root().and_downcast::<gtk::Window>();
        let source = self.source.clone();
        let navigation = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let count = match source.tagged_count(tag).await {
                Ok(count) => count,
                Err(error) => {
                    if let Some(navigation) = navigation.upgrade() {
                        navigation.notifications.show(&error);
                    }
                    return;
                }
            };
            if !albums::confirm_delete_tag(parent, &name, count).await {
                return;
            }
            let Some(asked) = navigation.upgrade() else {
                return;
            };
            asked.write(async move {
                let started = Instant::now();
                let result = source.delete_tag(tag).await;
                let Some(navigation) = navigation.upgrade() else {
                    return;
                };
                match result {
                    Ok(deleted) => {
                        glister_profiler::profile!(
                            "tags: {} tags deleted in {:.2}ms",
                            deleted.len(),
                            started.elapsed().as_secs_f64() * 1000.0
                        );
                        navigation.record(
                            Entry {
                                what: format!("deleted the tag “{name}”"),
                                undo: Step::Change(LibraryChange::RestoreTags(deleted)),
                                redo: Step::Change(LibraryChange::DeleteTag(tag)),
                                items: Vec::new(),
                            },
                            true,
                        );
                        // Leaves its page.
                        navigation.tags_changed();
                    }
                    Err(error) => navigation.notifications.show(&error),
                }
            });
        });
    }

    /// An album or a tag dragged in the sidebar was dropped at `place`.
    fn sidebar_moved(self: &Rc<Self>, dragged: Destination, place: DropPlace) {
        match dragged {
            Destination::Album(album) => self.move_album(album, place),
            Destination::Tag(tag) => self.move_tag(tag, place),
            _ => {}
        }
    }

    /// Moves `album` where its row was dropped: into the folder dropped
    /// on, or the folder of the album dropped on; with that album into a
    /// new folder, made at once and named in its row, if it is in none; or
    /// out of its folder.
    fn move_album(self: &Rc<Self>, album: AlbumId, place: DropPlace) {
        let Some(name) = self.album_name(album) else {
            return;
        };
        let onto = match place {
            DropPlace::Top => {
                let what = format!("moved the album “{name}” out of its folder");
                return self.place_albums(vec![(album, None)], what, None);
            }
            DropPlace::AlbumFolder(folder) => Err(folder),
            DropPlace::Row(Destination::Album(onto)) => match self.album(onto) {
                Some(Album {
                    folder: Some(folder),
                    ..
                }) => Err(folder),
                Some(onto) => Ok(onto),
                None => return,
            },
            DropPlace::Row(_) => return,
        };
        let onto = match onto {
            Ok(onto) => onto,
            Err(folder) => {
                let what = format!("moved the album “{name}” into the folder “{folder}”");
                return self.place_albums(vec![(album, Some(folder))], what, None);
            }
        };
        let folder = new_folder_name(
            self.albums
                .borrow()
                .iter()
                .filter_map(|known| known.folder.as_deref()),
        );
        let what = format!(
            "put the albums “{}” and “{name}” in a new folder",
            onto.name
        );
        let places = vec![
            (onto.id, Some(folder.clone())),
            (album, Some(folder.clone())),
        ];
        self.place_albums(places, what, Some(folder));
    }

    /// Edits the name of the albums' folder `folder` in its row: the name
    /// typed renames it.
    fn name_album_folder(self: &Rc<Self>, folder: String) {
        let window = Rc::downgrade(self);
        self.sidebar
            .name_folder(&Folder::Albums(folder.clone()), move |name| {
                if let Some(navigation) = window.upgrade() {
                    navigation.rename_album_folder(&folder, name);
                }
            });
    }

    /// The albums of the folder `folder` go back to the top, one action
    /// to undo; the folder goes with them.
    fn ungroup_album_folder(self: &Rc<Self>, folder: &str) {
        let places = self
            .albums
            .borrow()
            .iter()
            .filter(|known| known.folder.as_deref() == Some(folder))
            .map(|known| (known.id, None))
            .collect();
        let what = format!("ungrouped the folder “{folder}”");
        self.place_albums(places, what, None);
    }

    /// The albums' folder `folder` takes the `name` typed in its row: its
    /// albums go in the folder of that name, one action to undo.
    fn rename_album_folder(self: &Rc<Self>, folder: &str, name: String) {
        let places = self
            .albums
            .borrow()
            .iter()
            .filter(|known| known.folder.as_deref() == Some(folder))
            .map(|known| (known.id, Some(name.clone())))
            .collect();
        let what = format!("renamed the folder “{folder}” to “{name}”");
        self.place_albums(places, what, None);
    }

    /// Puts each album in the folder beside it, or at the top, as one
    /// action to undo, `what` saying what it does. The sidebar shows it:
    /// no note. Then `new`, the folder just made, is named in its row.
    fn place_albums(
        self: &Rc<Self>,
        places: Vec<(AlbumId, Option<String>)>,
        what: String,
        new: Option<String>,
    ) {
        // Those that move, and where they are.
        let (places, before): (Vec<_>, Vec<_>) = places
            .into_iter()
            .filter_map(|(album, folder)| {
                let now = self.album(album)?.folder;
                (now != folder).then_some(((album, folder), (album, now)))
            })
            .unzip();
        if places.is_empty() {
            return;
        }
        let started = Instant::now();
        let change = LibraryChange::PlaceAlbums(places.clone());
        self.store(change, move |navigation, _| {
            glister_profiler::profile!(
                "sidebar: {} albums moved in {:.2}ms",
                places.len(),
                started.elapsed().as_secs_f64() * 1000.0
            );
            navigation.record(
                Entry {
                    what,
                    undo: Step::Change(LibraryChange::PlaceAlbums(before)),
                    redo: Step::Change(LibraryChange::PlaceAlbums(places)),
                    items: Vec::new(),
                },
                false,
            );
            let (read, navigation) = (navigation.read_albums(), Rc::downgrade(navigation));
            glib::spawn_future_local(async move {
                read.await;
                if let (Some(navigation), Some(folder)) = (navigation.upgrade(), new) {
                    navigation.name_album_folder(folder);
                }
            });
        });
    }

    /// Moves `tag` where its row was dropped: under the tag dropped on, if
    /// that one is a folder (it has tags under it); with that tag into a
    /// new folder beside it, made at once and named in its row, if it is
    /// not; or to the top.
    /// Dropped on a tag under itself, it stays.
    fn move_tag(self: &Rc<Self>, tag: TagId, place: DropPlace) {
        let Some(name) = self.tag_name(tag) else {
            return;
        };
        let onto = match place {
            DropPlace::Top => {
                let what = format!("moved the tag “{name}” to the top");
                return self.move_tags(vec![tag], None, None, what);
            }
            DropPlace::Row(Destination::Tag(onto)) => onto,
            DropPlace::Row(_) | DropPlace::AlbumFolder(_) => return,
        };
        let (onto_name, parent, folder) = {
            let tags = self.tags.borrow();
            let Some(known) = tags.iter().find(|known| known.id == onto) else {
                return;
            };
            // The tags above the one dropped on, as far as the tree goes.
            let mut above = known.parent;
            let mut levels = 0;
            while let Some(id) = above.filter(|_| levels < tags.len()) {
                if id == tag {
                    return;
                }
                above = tags
                    .iter()
                    .find(|known| known.id == id)
                    .and_then(|known| known.parent);
                levels += 1;
            }
            // A tag with tags under it is a folder; any other gets a new
            // one beside it.
            let is_folder = tags.iter().any(|other| other.parent == Some(onto));
            let folder = (!is_folder).then(|| {
                let beside = tags.iter().filter(|other| other.parent == known.parent);
                new_folder_name(beside.map(|other| other.name.as_str()))
            });
            (known.name.clone(), known.parent, folder)
        };
        let Some(folder) = folder else {
            let what = format!("moved the tag “{name}” into “{onto_name}”");
            return self.move_tags(vec![tag], Some(onto), None, what);
        };
        let what = format!("put the tags “{onto_name}” and “{name}” in a new folder");
        self.move_tags(vec![onto, tag], parent, Some(folder), what);
    }

    /// Moves `tags` under `parent`, or under a new tag named `folder` made
    /// there, which is then named in its row, as one action to undo,
    /// `what` saying what it does. The sidebar shows it: no note, unless a
    /// folder left empty went away.
    fn move_tags(
        self: &Rc<Self>,
        tags: Vec<TagId>,
        parent: Option<TagId>,
        folder: Option<String>,
        what: String,
    ) {
        let (source, navigation) = (self.source.clone(), Rc::downgrade(self));
        self.write(async move {
            let started = Instant::now();
            let result = source.move_tags(tags, parent, folder).await;
            let Some(navigation) = navigation.upgrade() else {
                return;
            };
            let moved = match result {
                Ok(moved) => moved,
                Err(error) => return navigation.notifications.show(&error),
            };
            // Dropped where it is already.
            if moved.before.parents.is_empty() {
                return;
            }
            glister_profiler::profile!(
                "sidebar: {} tags moved in {:.2}ms",
                moved.before.parents.len(),
                started.elapsed().as_secs_f64() * 1000.0
            );
            // The folder made, if one was asked for.
            let new = moved.after.restored.first().map(|folder| folder.id);
            let gone: Vec<String> = moved
                .before
                .restored
                .iter()
                .map(|tag| format!("“{}”", tag.name))
                .collect();
            let what = if gone.is_empty() {
                what
            } else {
                format!("{what}; {}, left empty, went away", gone.join(", "))
            };
            navigation.record(
                Entry {
                    what,
                    undo: Step::Change(LibraryChange::PlaceTags(moved.before)),
                    redo: Step::Change(LibraryChange::PlaceTags(moved.after)),
                    items: Vec::new(),
                },
                !gone.is_empty(),
            );
            let (shown, navigation) = (navigation.show_tags_changed(), Rc::downgrade(&navigation));
            glib::spawn_future_local(async move {
                shown.await;
                let (Some(navigation), Some(folder)) = (navigation.upgrade(), new) else {
                    return;
                };
                let window = Rc::downgrade(&navigation);
                navigation
                    .sidebar
                    .name_folder(&Folder::Tag(folder), move |name| {
                        if let Some(navigation) = window.upgrade() {
                            navigation.rename_tag_to(folder, name);
                        }
                    });
            });
        });
    }

    /// Tags changed: the sidebar, the tag shown, the tags over the
    /// pictures and the viewer's inspector follow.
    fn tags_changed(self: &Rc<Self>) {
        glib::spawn_future_local(self.show_tags_changed());
    }

    /// As [`Self::tags_changed`]; completes once the sidebar lists the
    /// tags as they are.
    fn show_tags_changed(self: &Rc<Self>) -> LocalFuture<()> {
        let read = self.read_tags();
        if matches!(self.current.get(), Page::Tag(_) | Page::TagSuggestions(_))
            || self.shows_search()
        {
            self.refresh_collection();
        }
        self.labels_changed();
        self.viewer.tags_changed();
        read
    }

    /// Tags or places changed: the timelines read again those they show
    /// over their pictures.
    fn labels_changed(&self) {
        let person = self.people.as_ref().map(|people| &people.person.timeline);
        for view in [Some(&self.photos), Some(&self.collection.timeline), person]
            .into_iter()
            .flatten()
        {
            view.labels_changed();
        }
    }

    /// The hover cards and the viewer's inspector show so much of the
    /// world on the map of a picture's place.
    fn set_place_map(&self, shown: PlaceMap) {
        let person = self.people.as_ref().map(|people| &people.person.timeline);
        for view in [Some(&self.photos), Some(&self.collection.timeline), person]
            .into_iter()
            .flatten()
        {
            view.set_place_map(shown);
        }
        self.viewer.set_place_map(shown);
    }

    /// The place of `ids` changed: the places over the pictures and the
    /// viewer follow.
    fn places_changed(&self, ids: &[ItemId]) {
        self.labels_changed();
        self.viewer.places_changed(ids);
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

    /// The Trash holds `trash` now; the sidebar counts it, and Empty Trash
    /// says what emptying it frees, once read.
    fn set_trash(self: &Rc<Self>, trash: Vec<TimelineItem>) {
        self.sidebar.set_trash_count(trash.len());
        self.trash.replace(trash);
        let reading = self.trash_size_reading.get() + 1;
        self.trash_size_reading.set(reading);
        let size = self.source.trash_size();
        let navigation = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let size = size.await;
            let Some(navigation) = navigation.upgrade() else {
                return;
            };
            if navigation.trash_size_reading.get() != reading {
                return;
            }
            match size {
                Ok(bytes) => navigation.collection.set_trash_size(bytes),
                Err(error) => navigation.notifications.show(&error),
            }
        });
    }

    /// The timeline's items changed: Photos, its counts and the collection
    /// shown follow them. Hidden items stay out of Photos and its counts.
    fn timeline_changed(self: &Rc<Self>) {
        let all = self.items.borrow();
        let items: Vec<TimelineItem> = all.iter().filter(|item| !item.hidden).cloned().collect();
        let hidden = all.len() - items.len();
        drop(all);
        let videos = items
            .iter()
            .filter(|item| matches!(item.kind, MediaKind::Video { .. }))
            .count();
        self.sidebar.set_counts(items.len() - videos, videos);
        self.sidebar
            .set_no_date_count(items.iter().filter(|item| !item.dated).count());
        self.sidebar.set_hidden_count(hidden);
        self.sidebar.set_missing_count(self.missing_items().len());
        self.show_heavy_counts();
        self.photos.set_items(items);
        self.refresh_collection();
        // A date changed, or items came or went: the day is read again,
        // and the events' counts and covers.
        self.read_on_this_day();
        glib::spawn_future_local(self.read_events());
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
        self.look_for_duplicates(false);
        // The tags count items out of the Trash.
        glib::spawn_future_local(self.read_tags());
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
    /// pages that show them; those that replacements took the place of are
    /// put back as their items' files instead ([`Self::put_back`]).
    fn restore(self: &Rc<Self>, items: Vec<TimelineItem>) {
        // A file a replacement took the place of comes back as its item's.
        let (replaced, items): (Vec<TimelineItem>, Vec<TimelineItem>) =
            items.into_iter().partition(|item| item.replaced);
        if !replaced.is_empty() {
            self.put_back(replaced.iter().map(|item| item.id).collect());
        }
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
        self.look_for_duplicates(false);
        glib::spawn_future_local(self.read_tags());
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
        albums::ask_name(
            &self.sidebar.new_album_row(),
            "",
            "Album name",
            "Create",
            move |name| {
                if let Some(navigation) = navigation.upgrade() {
                    navigation.create_album(name, None);
                }
            },
        );
    }

    /// Asks for a name for a smart album saving the search shown, from its
    /// "Save as smart album…", starting from the query, then opens it.
    fn save_search(self: &Rc<Self>) {
        let query = self.search.text().trim().to_owned();
        if self.current.get() != Page::Search || query.is_empty() {
            return;
        }
        let navigation = Rc::downgrade(self);
        albums::ask_name(
            &header_actions::anchor(&self.collection.save_search),
            &query.clone(),
            "Album name",
            "Save",
            move |name| {
                if let Some(navigation) = navigation.upgrade() {
                    navigation.create_album(name, Some(query.clone()));
                }
            },
        );
    }

    /// Creates an empty album named `name`, or a smart album saving
    /// `query`, then opens it.
    fn create_album(self: &Rc<Self>, name: String, query: Option<String>) {
        let (source, weak) = (self.source.clone(), Rc::downgrade(self));
        self.write(async move {
            let result = match query.clone() {
                Some(query) => source.create_smart_album(name.clone(), query).await,
                None => source.create_album(name.clone(), Vec::new()).await,
            };
            let Some(navigation) = weak.upgrade() else {
                return;
            };
            match result {
                Ok(album) => {
                    let kind = if query.is_some() {
                        "smart album"
                    } else {
                        "album"
                    };
                    // Its page shows it: no note.
                    navigation.record(
                        Entry {
                            what: format!("created the {kind} “{name}”"),
                            undo: Step::Change(LibraryChange::DeleteAlbum(album)),
                            redo: Step::Change(LibraryChange::RestoreAlbum {
                                album,
                                name,
                                query,
                                folder: None,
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
    }

    /// Asks for the event shown's new name, from its Rename button.
    fn rename_event(self: &Rc<Self>) {
        let Page::Event(event) = self.current.get() else {
            return;
        };
        let Some(known) = self.event(event) else {
            return;
        };
        let old = event_title(&known);
        let current = known.name.clone().unwrap_or_default();
        let navigation = Rc::downgrade(self);
        albums::ask_name(
            &header_actions::anchor(&self.collection.rename),
            &current,
            "Event name",
            "Rename",
            move |name| {
                let Some(navigation) = navigation
                    .upgrade()
                    .filter(|_| Some(&name) != known.name.as_ref())
                else {
                    return;
                };
                let change = LibraryChange::RenameEvent {
                    event,
                    name: Some(name.clone()),
                };
                let (old, before) = (old.clone(), known.name.clone());
                navigation.store(change, move |navigation, _| {
                    // The title shows it: no note.
                    navigation.record(
                        Entry {
                            what: format!("renamed the event “{old}” to “{name}”"),
                            undo: Step::Change(LibraryChange::RenameEvent {
                                event,
                                name: before,
                            }),
                            redo: Step::Change(LibraryChange::RenameEvent {
                                event,
                                name: Some(name),
                            }),
                            items: Vec::new(),
                        },
                        false,
                    );
                    glib::spawn_future_local(navigation.read_events());
                });
            },
        );
    }

    /// Makes `item` the cover of the event shown, from its pictures' menu.
    fn set_event_cover(self: &Rc<Self>, item: ItemId) {
        let Page::Event(event) = self.current.get() else {
            return;
        };
        let Some(known) = self.event(event) else {
            return;
        };
        let (before, title) = (known.key, event_title(&known));
        let change = LibraryChange::SetEventKey {
            event,
            item: Some(item),
        };
        self.store(change, move |navigation, _| {
            // Nothing on the page shows it: a note says so.
            navigation.record(
                Entry {
                    what: format!("set the cover of “{title}”"),
                    undo: Step::Change(LibraryChange::SetEventKey {
                        event,
                        item: before,
                    }),
                    redo: Step::Change(LibraryChange::SetEventKey {
                        event,
                        item: Some(item),
                    }),
                    items: Vec::new(),
                },
                true,
            );
            glib::spawn_future_local(navigation.read_events());
        });
    }

    /// Merges the events whose cards are selected, from the Events page's
    /// Merge button.
    fn merge_events(self: &Rc<Self>) {
        let events = self.events_page.selected();
        if events.len() < 2 {
            return;
        }
        let (source, navigation) = (self.source.clone(), Rc::downgrade(self));
        self.write(async move {
            let count = events.len();
            let merged = source.merge_events(events).await;
            let Some(navigation) = navigation.upgrade() else {
                return;
            };
            match merged {
                Ok(merged) => {
                    navigation.events_page.clear_selection();
                    navigation.record(
                        Entry {
                            what: format!("merged {count} events"),
                            items: merged.after.items.iter().map(|(item, _)| *item).collect(),
                            undo: Step::Change(LibraryChange::PlaceInEvents(merged.before)),
                            redo: Step::Change(LibraryChange::PlaceInEvents(merged.after)),
                        },
                        true,
                    );
                    navigation.read_events().await;
                }
                Err(error) => navigation.notifications.show(&error),
            }
        });
    }

    /// Moves `ids`, some of the event shown's pictures, to a new event:
    /// the rest stays.
    fn move_to_new_event(self: &Rc<Self>, ids: Vec<ItemId>) {
        if ids.is_empty() {
            return;
        }
        let what = format!("moved {} to a new event", self.items_text(&ids));
        let (source, navigation) = (self.source.clone(), Rc::downgrade(self));
        self.write(async move {
            let moved = source.move_to_new_event(ids).await;
            let Some(navigation) = navigation.upgrade() else {
                return;
            };
            match moved {
                Ok(moved) => {
                    navigation.record(
                        Entry {
                            what,
                            items: moved.after.items.iter().map(|(item, _)| *item).collect(),
                            undo: Step::Change(LibraryChange::PlaceInEvents(moved.before)),
                            redo: Step::Change(LibraryChange::PlaceInEvents(moved.after)),
                        },
                        true,
                    );
                    navigation.events_changed();
                }
                Err(error) => navigation.notifications.show(&error),
            }
        });
    }

    /// Items moved between events: the events are read again, and the
    /// event shown shows what it holds now.
    fn events_changed(self: &Rc<Self>) {
        glib::spawn_future_local(self.read_events());
        if let Page::Event(_) = self.current.get() {
            self.refresh_collection();
        }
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
            "Album name",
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

    /// Deletes `album`, once confirmed; its pictures stay. From the Delete
    /// button of its page, or from its row in the sidebar.
    fn delete_album(self: &Rc<Self>, album: AlbumId) {
        let Some(known) = self.album(album) else {
            return;
        };
        let (name, query, folder) = (known.name, known.query, known.folder);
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
                                    query: query.clone(),
                                    folder: folder.clone(),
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
            photos: view.selected_photos(),
            total: view.item_count(),
            single: view.single_selected().map(|(_, item)| item),
            favourites: view.selected_favourites(),
            hidden: view.selected_hidden(),
            library: view == self.photos,
            event: view == self.collection.timeline && matches!(self.current.get(), Page::Event(_)),
            // A smart album's pictures never leave it by hand.
            album: view == self.collection.timeline
                && matches!(
                    self.collection_of(self.current.get()),
                    Some(Collection::Album(_))
                ),
            tag: view == self.collection.timeline && matches!(self.current.get(), Page::Tag(_)),
            trash: view == self.collection.timeline && self.current.get() == Page::Trash,
            missing: view == self.collection.timeline && self.current.get() == Page::Missing,
            heavy: view == self.collection.timeline
                && self.current.get().heavy_kind().is_some()
                && self.shrinking.borrow().is_none(),
            heavy_elsewhere: self.shrinking.borrow().is_none()
                && self.heavy_selected(&view).is_some(),
            originals_missing: view.selected_missing(&self.missing.borrow()),
            people: self.enabled.get(),
        });
        self.collection
            .accept_suggestions
            .set_visible(selected.as_ref().is_some_and(|selected| selected.count > 0));
        self.selection.update(selected.as_ref());
    }

    /// Opens the crop mode on the photo the viewer shows, else on the one
    /// photo selected in the timeline shown, in the viewer.
    fn crop_shown(self: &Rc<Self>) {
        if self.viewer.is_open() || self.open_selected(false) {
            self.viewer.crop_shown();
        }
    }

    /// Crops and levels the photo shown, or the one selected, as the
    /// crop mode's Auto proposes, at once; in the mode, runs its Auto.
    /// Whether there was a photo.
    fn auto_crop_shown(self: &Rc<Self>) -> bool {
        (self.viewer.is_open() || self.open_selected(false)) && self.viewer.auto_crop()
    }

    /// Opens the Edit card on the photo the viewer shows, or the trim row
    /// under its video, or closes it; else on the one item selected in
    /// the timeline shown, in the viewer. Whether the item may be edited.
    fn edit_shown(self: &Rc<Self>) -> bool {
        (self.viewer.is_open() || self.open_selected(true)) && self.viewer.toggle_editing()
    }

    /// Opens the viewer on the one item selected in the timeline shown,
    /// to edit it: a photo, or a video if `videos`, whose original is
    /// there, and not in the Trash. Whether it did.
    fn open_selected(self: &Rc<Self>, videos: bool) -> bool {
        if self.current.get() == Page::Trash {
            return false;
        }
        let Some(view) = self.shown_timeline() else {
            return false;
        };
        let Some((index, item)) = view.single_selected() else {
            return false;
        };
        if (item.kind != MediaKind::Photo && !videos) || self.missing.borrow().contains(&item.id) {
            return false;
        }
        self.open(view.items(), index as usize, Some(&view), Opening::Item);
        true
    }

    /// Rotates the photo the viewer shows, else the photos selected in
    /// the timeline shown, a quarter turn: whether there was any.
    fn rotate_shown(self: &Rc<Self>, turn: Turn) -> bool {
        if self.viewer.is_open() {
            return match self.viewer.to_rotate() {
                Some(item) => self.rotate(vec![item], turn),
                None => false,
            };
        }
        if self.current.get() == Page::Trash {
            return false;
        }
        match self.shown_timeline() {
            Some(view) => self.rotate(view.selected_items(), turn),
            None => false,
        }
    }

    /// Rotates `items` whose original is there a quarter turn: whether
    /// there are any. The photos turn once the changes asked before are
    /// stored: only how the library shows them changes; every view then
    /// shows them turned, and the rotation can be undone. The videos' files
    /// are written again turned, once the user agrees
    /// ([`Self::edit_videos`]).
    fn rotate(self: &Rc<Self>, items: Vec<TimelineItem>, turn: Turn) -> bool {
        let (ids, videos): (Vec<TimelineItem>, Vec<TimelineItem>) = {
            let missing = self.missing.borrow();
            items
                .into_iter()
                .filter(|item| !missing.contains(&item.id))
                .partition(|item| item.kind == MediaKind::Photo)
        };
        let ids: Vec<ItemId> = ids.iter().map(|item| item.id).collect();
        if !videos.is_empty() {
            self.edit_videos(
                videos.iter().map(|item| item.id).collect(),
                VideoEdit::Turn(turn),
            );
        }
        if ids.is_empty() {
            return !videos.is_empty();
        }
        let source = self.source.clone();
        let navigation = Rc::downgrade(self);
        self.write(async move {
            let rotated = source.rotate(ids, turn).await;
            let Some(navigation) = navigation.upgrade() else {
                return;
            };
            match rotated {
                Ok(rotated) => {
                    let ids: Vec<ItemId> = rotated.after.iter().map(|photo| photo.id).collect();
                    if ids.is_empty() {
                        return;
                    }
                    navigation.turned(&ids);
                    let way = match turn {
                        Turn::Left => "left",
                        Turn::Right => "right",
                    };
                    navigation.record(
                        Entry {
                            what: format!(
                                "rotated {} {way}",
                                format::photos_and_videos(ids.len() as u32, 0)
                            ),
                            undo: Step::Orientations(rotated.before),
                            redo: Step::Orientations(rotated.after),
                            items: ids,
                        },
                        false,
                    );
                }
                Err(error) => navigation.notifications.show(&error),
            }
        });
        true
    }

    /// Stores `edit` of the photo `id`, once the changes asked before are
    /// stored, as one step to undo; every view then shows it.
    fn edit(self: &Rc<Self>, id: ItemId, edit: Edit) {
        let source = self.source.clone();
        let navigation = Rc::downgrade(self);
        // The card set the colours it shows; any other edit changes them
        // under it.
        let by_card = matches!(edit, Edit::Colours(_));
        self.write(async move {
            let (changed, what) = match edit {
                Edit::Colours(colours) => (source.set_colours(id, colours).await, "edited a photo"),
                Edit::Crop(crop) => (source.set_crop(id, crop).await, "cropped a photo"),
                Edit::RedEyes(eyes) => (
                    source.set_red_eyes(id, eyes).await,
                    "fixed a photo's red eyes",
                ),
                Edit::Revert => (source.revert_edits(id).await, "reverted a photo"),
            };
            let Some(navigation) = navigation.upgrade() else {
                return;
            };
            match changed {
                Ok(changed) => {
                    navigation.edited(&[id], by_card);
                    navigation.record(
                        Entry {
                            what: what.to_owned(),
                            undo: Step::Edits(vec![changed.before]),
                            redo: Step::Edits(vec![changed.after]),
                            items: vec![id],
                        },
                        false,
                    );
                }
                Err(error) => {
                    navigation.notifications.show(&error);
                    // The card shows what the library holds, not what failed.
                    navigation.edited(&[id], false);
                }
            }
        });
    }

    /// The photos `ids` are shown with other edits: their thumbnails are
    /// made again, and the viewer shows them, and the Edit card their
    /// edits unless they are its own (`by_card`).
    fn edited(self: &Rc<Self>, ids: &[ItemId], by_card: bool) {
        let ids: HashSet<ItemId> = ids.iter().copied().collect();
        crate::thumbnails::forget_all();
        crate::face_avatar::forget_all();
        self.viewer.edited(&ids, by_card);
    }

    /// The photos and videos `ids` are now shown a quarter turn away: their
    /// thumbnails are made again, and the viewer shows them turned. The
    /// timeline is read again with their new shapes; a person's photos,
    /// which that leaves as they are, take them here.
    fn turned(self: &Rc<Self>, ids: &[ItemId]) {
        let ids: HashSet<ItemId> = ids.iter().copied().collect();
        crate::thumbnails::forget_all();
        // Their faces' crops turn too.
        crate::face_avatar::forget_all();
        self.viewer.turned(&ids);
        if let Some(people) = &self.people {
            let person = &people.person.timeline;
            let mut theirs = person.items();
            if theirs.iter().any(|item| ids.contains(&item.id)) {
                for item in &mut theirs {
                    if ids.contains(&item.id) {
                        item.aspect_ratio = 1.0 / item.aspect_ratio.max(f32::MIN_POSITIVE);
                    }
                }
                person.set_items(theirs);
            }
        }
    }

    /// The grid of faces shown, if any, and not under the viewer.
    fn shown_face_grid(&self) -> Option<&FaceGrid> {
        if self.viewer.is_open() {
            return None;
        }
        self.people.as_ref()?.shown_grid()
    }

    /// Clears the selection of the timeline, the grid of faces or the
    /// event cards shown. Whether it had one.
    fn clear_selection(&self) -> bool {
        if self.current.get() == Page::Events && !self.viewer.is_open() {
            return self.events_page.clear_selection();
        }
        match self.shown_face_grid() {
            Some(grid) => grid.clear_selection(),
            None => self
                .shown_timeline()
                .is_some_and(|view| view.clear_selection()),
        }
    }

    /// Runs the window's shortcut for `command`: whether it was taken.
    /// The picture's shortcuts act on the picture the viewer shows, else
    /// on the selection.
    fn shortcut(self: &Rc<Self>, command: Command) -> bool {
        // The card ("Export…", "Shrink…") shows over the pictures: Esc
        // closes it, and no other shortcut acts on what lies under it.
        if self.card.is_open() {
            return command == Command::Back && self.card.close();
        }
        let viewing = self.viewer.is_open();
        let viewed = self.viewer.current().filter(|_| viewing);
        let window = self.stack.root().and_downcast::<gtk::Window>();
        match command {
            Command::ShowShortcuts => {
                if let Some(window) = window {
                    shortcuts::show(&window);
                }
                true
            }
            Command::Quit => {
                if let Some(window) = window {
                    window.close();
                }
                true
            }
            // The main menu's and the sidebar's: the viewer hides them.
            Command::MainMenu if !viewing => {
                self.main_menu.popup();
                true
            }
            Command::Settings if !viewing => {
                self.show_settings(Tab::Library);
                true
            }
            Command::ImportFolder if !viewing => {
                self.import(None, None);
                true
            }
            Command::Paste if !viewing => self.paste_files(),
            Command::Search if !viewing => {
                self.search_field.open();
                true
            }
            Command::ToggleSidebar if !viewing => {
                self.sidebar_toggle
                    .set_active(!self.sidebar_toggle.is_active());
                true
            }
            Command::Back => {
                if !self.clear_selection() {
                    self.back();
                }
                true
            }
            Command::Undo => {
                self.undo_or_redo(Direction::Undo);
                true
            }
            Command::Redo => {
                self.undo_or_redo(Direction::Redo);
                true
            }
            Command::SelectAll => match self.shown_face_grid() {
                Some(grid) => {
                    grid.select_all();
                    true
                }
                // The files to import, not the library's.
                None if matches!(
                    self.current.get(),
                    Page::FolderImport | Page::DeviceImport(_)
                ) =>
                {
                    self.folder_import.choose_all()
                }
                None => self.selection.activate(Action::SelectAll),
            },
            Command::SelectNone => match self.shown_face_grid() {
                Some(grid) => grid.clear_selection(),
                None => self.selection.activate(Action::SelectNone),
            },
            Command::Copy if viewing => self.viewer.share(Share::Copy),
            Command::Copy => self.selection.activate(Action::Share(Share::Copy)),
            Command::ChangeDate => match viewed {
                Some(item) => {
                    self.change_dates(vec![item]);
                    true
                }
                None => self.selection.activate(Action::ChangeDate),
            },
            Command::SetPlace => match viewed {
                Some(item) => {
                    self.set_place(vec![item]);
                    true
                }
                None => self.selection.activate(Action::SetPlace),
            },
            Command::Export if viewing => self.viewer.share(Share::Export),
            Command::Export => self.selection.activate(Action::Share(Share::Export)),
            Command::Print => match viewed {
                Some(item) if item.kind == MediaKind::Photo => {
                    self.print(vec![item]);
                    true
                }
                Some(_) => false,
                None => self.selection.activate(Action::Print),
            },
            Command::Favourite if viewing => self.viewer.toggle_favourite(),
            Command::Favourite => {
                self.selection.activate(Action::AddFavourite)
                    || self.selection.activate(Action::RemoveFavourite)
            }
            Command::Edit => self.edit_shown(),
            Command::AutoCrop => self.auto_crop_shown(),
            Command::RotateLeft => self.rotate_shown(Turn::Left),
            Command::RotateRight => self.rotate_shown(Turn::Right),
            Command::AddTag => match viewed {
                Some(item) => {
                    let chooser = self.choose_tag(vec![item], &self.viewer.tag_anchor());
                    // Its anchor is in the header, which must stay.
                    self.viewer.keep_header_while(&chooser);
                    true
                }
                None => self.selection.activate(Action::AddTag),
            },
            // Not in the Trash, nor during a slideshow.
            Command::Slideshow if viewing => self.viewer.start_slideshow(),
            Command::Slideshow => self.selection.activate(Action::Slideshow),
            Command::Delete if viewing => self.delete_shown(),
            // On an album or a tag in the sidebar, Delete is about it, not
            // about the pictures selected.
            Command::Delete => match self.sidebar.focused() {
                Some(Destination::Album(album)) => {
                    self.delete_album(album);
                    true
                }
                Some(Destination::Tag(tag)) => {
                    self.delete_tag(tag);
                    true
                }
                // An album folder is ungrouped from its menu.
                _ if self.sidebar.folder_focused() => true,
                _ => {
                    self.selection.activate(Action::MoveToTrash)
                        || self.selection.activate(Action::DeleteForGood)
                }
            },
            // The main menu's over the viewer, and the timeline's and the
            // viewer's own.
            _ => false,
        }
    }

    /// Does `action` on the selection of the timeline shown.
    fn act(self: &Rc<Self>, action: Action) {
        let Some(view) = self.shown_timeline() else {
            return;
        };
        match action {
            Action::Open | Action::Faces => {
                if let Some((index, _)) = view.single_selected() {
                    let opening = if action == Action::Faces {
                        Opening::Faces
                    } else {
                        Opening::Item
                    };
                    self.open(view.items(), index as usize, Some(&view), opening);
                }
            }
            Action::Slideshow => {
                // A single picture selected starts the view's slideshow.
                let (items, index) = if view.selection_count() > 1 {
                    (view.selected_items(), 0)
                } else {
                    let index = view.single_selected().map_or(0, |(index, _)| index);
                    (view.items(), index as usize)
                };
                self.open(items, index, Some(&view), Opening::Slideshow);
            }
            Action::ChangeDate => self.change_dates(view.selected_items()),
            Action::SetPlace => self.set_place(view.selected_items()),
            Action::ReplaceWith => {
                if let Some((_, item)) = view.single_selected() {
                    self.replace_with(item);
                }
            }
            Action::ShowInFolder => {
                if let Some((_, item)) = view.single_selected() {
                    self.show_in_folder(&item);
                }
            }
            Action::ShowNearby => {
                if let Some((_, item)) = view.single_selected() {
                    self.go(Page::Nearby(item.id));
                }
            }
            Action::ShowInLibrary => {
                if let Some((_, item)) = view.single_selected() {
                    if self.photos.select_only(item.id) {
                        self.go(Page::Photos);
                        self.photos.reveal(item.id);
                    } else {
                        self.notifications.show("Photos does not show this one.");
                    }
                }
            }
            Action::Print => self.print(view.selected_items()),
            Action::Share(share) => self.share(share, view.selected_items()),
            Action::SelectAll => view.select_all(),
            Action::SelectNone => {
                view.clear_selection();
            }
            Action::AddFavourite | Action::RemoveFavourite => {
                let ids = view.selected_items().iter().map(|item| item.id).collect();
                self.set_favourite(ids, action == Action::AddFavourite);
            }
            Action::Hide | Action::Unhide => {
                let ids = view.selected_items().iter().map(|item| item.id).collect();
                self.set_hidden(ids, action == Action::Hide);
            }
            Action::SetEventCover => {
                if let Some((_, item)) = view.single_selected() {
                    self.set_event_cover(item.id);
                }
            }
            Action::MoveToNewEvent => {
                let ids: Vec<ItemId> = view.selected_items().iter().map(|item| item.id).collect();
                self.move_to_new_event(ids);
            }
            Action::AddToAlbum => {
                if let Some(button) = self.selection.button(Action::AddToAlbum) {
                    let anchor = header_actions::anchor(&button);
                    self.choose_album(view.selected_items(), &anchor);
                }
            }
            Action::RemoveFromAlbum => {
                if let Page::Album(album) = self.current.get() {
                    self.remove_from_album(album, &view.selected_items());
                }
            }
            Action::AddTag => {
                if let Some(button) = self.selection.button(Action::AddTag) {
                    let anchor = header_actions::anchor(&button);
                    self.choose_tag(view.selected_items(), &anchor);
                }
            }
            Action::RemoveTag => {
                if let Page::Tag(tag) = self.current.get() {
                    self.remove_tag(tag, &view.selected_items());
                }
            }
            Action::MoveToTrash => self.move_to_trash(view.selected_items()),
            Action::Restore => self.restore(view.selected_items()),
            Action::DeleteForGood => self.delete_for_good(view.selected_items(), false),
            Action::RemoveFromLibrary => self.remove_from_library(view.selected_items()),
            Action::RebuildThumbnails => self.rebuild_thumbnails(view.selected_items(), &view),
            Action::Shrink => match self.current.get().heavy_kind() {
                Some(kind) if view == self.collection.timeline => {
                    self.shrink(kind, view.selected_items());
                }
                _ => self.shrink_selected(&view),
            },
        }
    }

    /// Opens "Export…" for `items`, in timeline order, once the library
    /// said their sizes.
    fn export(self: &Rc<Self>, items: Vec<TimelineItem>) {
        let started = Instant::now();
        let sizes = self
            .source
            .export_sizes(items.iter().map(|item| item.id).collect());
        // Read from the library, not the values Settings were told: at
        // startup the library may not have answered Settings yet.
        let location = self.source.remove_location();
        let all_metadata = self.source.remove_all_metadata();
        let navigation = Rc::clone(self);
        glib::spawn_future_local(async move {
            let location = location
                .await
                .unwrap_or_else(|_| navigation.remove_location.get());
            let all_metadata = all_metadata
                .await
                .unwrap_or_else(|_| navigation.remove_all_metadata.get());
            let sizes = sizes.await.ok();
            glister_profiler::profile!(
                "export: panel opened for {} items in {:.1}ms",
                items.len(),
                started.elapsed().as_secs_f64() * 1000.0
            );
            // Weakly: the notifications keep it.
            let weak = Rc::downgrade(&navigation);
            let show_in_files = Rc::new(move |copy: PathBuf| {
                if let Some(navigation) = weak.upgrade() {
                    navigation.show_file_in_folder(copy);
                }
            });
            navigation.export_panel.open(
                &items,
                sizes,
                export_dialog::metadata(location, all_metadata),
                show_in_files,
            );
        });
    }

    /// Opens the print dialog for the photos among `items`, in timeline
    /// order.
    fn print(self: &Rc<Self>, items: Vec<TimelineItem>) {
        let Some(window) = self.stack.root().and_downcast::<gtk::Window>() else {
            return;
        };
        let photos = print::photos(&items);
        if photos.is_empty() {
            return;
        }
        let source = Rc::clone(&self.source);
        print::print(
            &window,
            photos,
            move |id| source.picture(id),
            Rc::clone(&self.print_choices),
            self.notifications.clone(),
        );
    }

    /// Opens "Change date…" for `items`, in timeline order, then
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

    /// Opens "Set place…" for `items`, in timeline order, once the
    /// library said where they were taken, then gives those the dialog
    /// changes the position the user chose.
    fn set_place(self: &Rc<Self>, items: Vec<TimelineItem>) {
        let Some(window) = self.stack.root().and_downcast::<gtk::Window>() else {
            return;
        };
        let navigation = Rc::downgrade(self);
        let source = self.source.clone();
        glib::spawn_future_local(async move {
            let ids = items.iter().map(|item| item.id).collect();
            let places = source.selection_places(ids).await;
            let Some(asked) = navigation.upgrade() else {
                return;
            };
            let places = match places {
                Ok(places) => places,
                Err(error) => {
                    asked.notifications.show(&error);
                    return;
                }
            };
            let finder = source.clone();
            let changing = items.clone();
            place_dialog::open(
                &window,
                items,
                places,
                asked.last_place.get(),
                source.atlas(),
                move |text| finder.find_places(text),
                move |ids, position| {
                    let Some(asked) = navigation.upgrade() else {
                        return;
                    };
                    asked.last_place.set(Some(position));
                    let source = asked.source.clone();
                    let (navigation, items) = (navigation.clone(), changing.clone());
                    asked.write(async move {
                        let changed = source.set_place(ids, position).await;
                        let Some(navigation) = navigation.upgrade() else {
                            return;
                        };
                        match changed {
                            Ok(changed) => {
                                let ids: Vec<ItemId> =
                                    changed.after.iter().map(|place| place.id).collect();
                                if ids.is_empty() {
                                    // Nothing to undo either: the history stays.
                                    navigation.notifications.show("Already at that place.");
                                    return;
                                }
                                navigation.places_changed(&ids);
                                let known: HashSet<ItemId> = ids.iter().copied().collect();
                                let items: Vec<TimelineItem> = items
                                    .into_iter()
                                    .filter(|item| known.contains(&item.id))
                                    .collect();
                                navigation.record(
                                    Entry {
                                        what: place_dialog::changed_what(&items),
                                        undo: Step::Places(changed.before),
                                        redo: Step::Places(changed.after),
                                        items: ids,
                                    },
                                    true,
                                );
                            }
                            Err(error) => navigation.notifications.show(&error),
                        }
                    });
                },
            );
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
            self.notifications
                .show_undoable(&what, self.undo_button(id));
        } else {
            self.notifications.show(&what);
        }
    }

    /// Records `entry` as [`Self::record`] does, noted. After an import,
    /// `report` is what it did: one note says both, with the Undo button,
    /// which undoes the entry, never the import.
    fn record_reported(self: &Rc<Self>, entry: Entry, report: Option<Report>) {
        let Some(mut report) = report else {
            self.record(entry, true);
            return;
        };
        report.summary = format!("{} {}", report.summary, sentence(&entry.what));
        let id = self.undo_history.borrow_mut().record(entry);
        let undo = (self.writes.none_waiting()).then(|| ("Undo", self.undo_button(id)));
        self.notifications.show_result(&report, undo);
    }

    /// What an Undo button for the entry `id` does: undoes it, if it is
    /// still the next to undo.
    fn undo_button(self: &Rc<Self>, id: EntryId) -> Box<dyn Fn()> {
        let navigation = Rc::downgrade(self);
        Box::new(move || {
            if let Some(navigation) = navigation.upgrade() {
                navigation
                    .go_through_history(Direction::Undo, move |history| history.take_to_undo(id));
            }
        })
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
        // What the Edit card shows is an action of its own, first.
        self.viewer.store_edits();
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
                Step::Places(places) => {
                    let result = source.restore_places(places).await;
                    let navigation = navigation.upgrade()?;
                    Some(result.map(|placed| navigation.places_changed(&placed)))
                }
                Step::Orientations(photos) => {
                    let result = source.restore_orientations(photos).await;
                    let navigation = navigation.upgrade()?;
                    Some(result.map(|turned| navigation.turned(&turned)))
                }
                Step::Edits(photos) => {
                    let result = source.restore_edits(photos).await;
                    let navigation = navigation.upgrade()?;
                    Some(result.map(|edited| navigation.edited(&edited, false)))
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
            LibraryChange::Hidden { hidden, .. } => {
                self.hidden_changed(&changed, *hidden);
            }
            LibraryChange::RenameEvent { .. } | LibraryChange::SetEventKey { .. } => {
                glib::spawn_future_local(self.read_events());
            }
            LibraryChange::PlaceInEvents(_) => self.events_changed(),
            LibraryChange::AddToAlbum { .. } | LibraryChange::RemoveFromAlbum { .. } => {
                self.refresh_collection();
            }
            LibraryChange::RenameAlbum { .. }
            | LibraryChange::DeleteAlbum(_)
            | LibraryChange::RestoreAlbum { .. }
            | LibraryChange::PlaceAlbums(_) => {
                glib::spawn_future_local(self.read_albums());
            }
            LibraryChange::AddTag { .. }
            | LibraryChange::RemoveTag { .. }
            | LibraryChange::RenameTag { .. }
            | LibraryChange::DeleteTag(_)
            | LibraryChange::RestoreTags(_)
            | LibraryChange::PlaceTags(_) => self.tags_changed(),
            LibraryChange::MoveToTrash(_) => {
                self.trashed(&changed);
            }
            LibraryChange::Restore(_) => {
                self.restored(&changed);
            }
            // The timeline is read again.
            LibraryChange::Relink(_) => self.look_for_missing(),
            // The timeline is read again; the Trash holds other files.
            LibraryChange::PutBack(_) => {
                glib::spawn_future_local(self.read_trash());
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

    /// What the items `ids`, just added to an album or given a tag, are,
    /// in a sentence. Those an import `imported` a moment ago may not be
    /// in the timeline yet to tell photos from videos: they are counted.
    fn added_text(&self, ids: &[ItemId], imported: bool) -> String {
        if imported {
            counted(ids.len() as u32, "photo or video", "photos and videos")
        } else {
            self.items_text(ids)
        }
    }

    /// What an import does with files dropped on the sidebar's row for
    /// `destination` once the library holds them: adds them to its album,
    /// or gives them its tag.
    fn then_add(self: &Rc<Self>, destination: Destination) -> Option<Then> {
        let navigation = Rc::downgrade(self);
        match destination {
            Destination::Album(album) => Some(Then {
                label: format!("For the album “{}”", self.album_name(album)?),
                run: Box::new(move |items, report| {
                    if let Some(navigation) = navigation.upgrade() {
                        navigation.add_ids_to_album(album, items, report);
                    }
                }),
            }),
            Destination::Tag(tag) => Some(Then {
                label: format!("For the tag “{}”", self.tag_name(tag)?),
                run: Box::new(move |items, report| {
                    if let Some(navigation) = navigation.upgrade() {
                        navigation.add_tag_to_ids(tag, items, report);
                    }
                }),
            }),
            _ => None,
        }
    }

    /// What [`Self::then_add`] gives for the album or the tag shown: files
    /// dropped on its photos, or pasted among them, are meant for it. A
    /// smart album takes nothing by hand.
    fn then_add_here(self: &Rc<Self>) -> Option<Then> {
        match self.current.get() {
            Page::Album(album) if self.album_query(album).is_none() => {
                self.then_add(Destination::Album(album))
            }
            Page::Tag(tag) => self.then_add(Destination::Tag(tag)),
            _ => None,
        }
    }

    /// Offers to import the files another application copied, as
    /// [`Self::import_file_list`] does: whether the clipboard holds any.
    /// What Glister copied itself is a library original or a copy of one,
    /// which is not imported back.
    fn paste_files(self: &Rc<Self>) -> bool {
        let clipboard = self.stack.clipboard();
        if clipboard.is_local()
            || !clipboard
                .formats()
                .contains_type(gdk::FileList::static_type())
        {
            return false;
        }
        // For the page shown now, not the one shown once the files are read.
        let then = self.then_add_here();
        let navigation = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let files = clipboard
                .read_value_future(gdk::FileList::static_type(), glib::Priority::DEFAULT)
                .await;
            let Some(navigation) = navigation.upgrade() else {
                return;
            };
            match files.map(|files| files.get::<gdk::FileList>()) {
                Ok(Ok(files)) => navigation.import_file_list(&files, then),
                _ => navigation
                    .notifications
                    .show("Cannot read the files copied."),
            }
        });
        true
    }

    /// Offers to import `files`, dropped on the window or pasted: the
    /// import page lists them, and imports nothing until asked. Dropped
    /// on an album or a tag of the sidebar, or while one is shown, they
    /// are `then` added to it.
    fn import_file_list(self: &Rc<Self>, files: &gdk::FileList, then: Option<Then>) {
        let files: Vec<PathBuf> = files
            .files()
            .iter()
            .filter_map(|file| file.path())
            .collect();
        if files.is_empty() {
            self.notifications
                .show("Only files on this computer can be dropped or pasted.");
            return;
        }
        self.import(Some(ImportFrom::Files(files)), then);
    }

    /// Imports `from`, a folder or files, or a folder the user chooses,
    /// `then` adds its files to an album or gives them a tag. A
    /// library without a folder to copy into is given one first. While a
    /// folder or a device is read or imported, shows it instead.
    fn import(self: &Rc<Self>, from: Option<ImportFrom>, then: Option<Then>) {
        if self.folder_import.busy() {
            self.go(self.folder_import_as.get());
            // Refused, with why.
            if let Some(from) = from {
                self.folder_import.scan(from, then);
            }
            return;
        }
        let parent = self.stack.root().and_downcast::<gtk::Window>();
        let navigation = Rc::downgrade(self);
        let ready = self.library_folder_ready();
        glib::spawn_future_local(async move {
            if !ready.await {
                return;
            }
            let from = match from {
                Some(from) => Some(from),
                None => folder_import_page::choose_folder(parent)
                    .await
                    .map(ImportFrom::Folder),
            };
            if let (Some(from), Some(navigation)) = (from, navigation.upgrade())
                && navigation.folder_import.scan(from, then)
            {
                navigation.folder_import_as.set(Page::FolderImport);
                navigation.go(Page::FolderImport);
            }
        });
    }

    /// Imports from `device`, from its sidebar row, as [`Self::import`]
    /// imports a folder. Read already and not imported yet, the device
    /// shows again as it was: comparing a phone with the library takes
    /// minutes. Plugged in again, it is listed under a new id, and read
    /// again.
    fn import_device(self: &Rc<Self>, device: DeviceId) {
        let shown =
            self.folder_import_as.get() == Page::DeviceImport(device) && self.folder_import.ready();
        if self.folder_import.busy() || shown {
            self.go_top(self.folder_import_as.get());
            return;
        }
        let name = self
            .listed_devices
            .borrow()
            .iter()
            .find(|listed| listed.id == device)
            .map(|listed| listed.name.clone());
        let (Some(devices), Some(name)) = (self.devices.clone(), name) else {
            return;
        };
        let notifications = self.notifications.clone();
        let navigation = Rc::downgrade(self);
        let ready = self.library_folder_ready();
        glib::spawn_future_local(async move {
            if !ready.await {
                return;
            }
            let uri = match devices.open(device).await {
                Ok(uri) => uri,
                Err(error) => {
                    notifications.show(&error);
                    return;
                }
            };
            // Another import may have started while the device mounted.
            if let Some(navigation) = navigation.upgrade()
                && navigation.folder_import.scan(
                    ImportFrom::Device {
                        name,
                        uri,
                        all: false,
                    },
                    None,
                )
            {
                let page = Page::DeviceImport(device);
                navigation.folder_import_as.set(page);
                navigation.go_top(page);
            }
        });
    }

    /// The import page changed: its title shows if it is in sight, the
    /// device imported from shows its badge, and the folder read or
    /// imported its row.
    fn import_changed(&self) {
        if matches!(
            self.current.get(),
            Page::FolderImport | Page::DeviceImport(_)
        ) {
            self.title.set_label(&self.folder_import.title());
        }
        let importing = match self.folder_import_as.get() {
            Page::DeviceImport(device) if self.folder_import.importing() => Some(device),
            _ => None,
        };
        self.sidebar.set_importing(importing);
        self.sidebar
            .set_folder_import(self.folder_import.busy_folder().as_deref());
        // The folder's row, shown, is where the page is.
        self.sidebar.select(self.current.get().destination());
    }

    /// Ejects `device`, from its sidebar row, unless it is being read or
    /// imported; says when it may be unplugged.
    fn eject_device(&self, device: DeviceId) {
        let Some(devices) = self.devices.clone() else {
            return;
        };
        if self.folder_import.busy() && self.folder_import_as.get() == Page::DeviceImport(device) {
            self.notifications
                .show("The device is being imported from. Wait for the import, or cancel it.");
            return;
        }
        let name = self
            .listed_devices
            .borrow()
            .iter()
            .find(|listed| listed.id == device)
            .map(|listed| listed.name.clone())
            .unwrap_or_default();
        let notifications = self.notifications.clone();
        glib::spawn_future_local(async move {
            match devices.eject(device).await {
                Ok(()) => notifications.show(&format!("{name} can be unplugged.")),
                Err(error) => notifications.show(&error),
            }
        });
    }

    /// Completes with whether the library has a folder to copy imports
    /// into, asking the user for one if it has none yet.
    fn library_folder_ready(&self) -> LocalFuture<bool> {
        let parent = self.stack.root().and_downcast::<gtk::Window>();
        let (source, notifications) = (self.source.clone(), self.notifications.clone());
        Box::pin(async move {
            match source.library_folder().await {
                Ok(Some(_)) => true,
                Ok(None) => {
                    let Some(root) = folder_import_page::choose_library_folder(parent).await else {
                        return false;
                    };
                    match source.set_library_folder(root).await {
                        Ok(()) => true,
                        Err(error) => {
                            notifications.show(&error);
                            false
                        }
                    }
                }
                Err(error) => {
                    notifications.show(&error);
                    false
                }
            }
        })
    }

    /// The devices connected changed: the sidebar lists them again.
    fn devices_changed(&self) {
        let Some(devices) = &self.devices else {
            return;
        };
        let started = Instant::now();
        let listed = devices.devices();
        glister_profiler::profile!(
            "devices: {} listed in {:.2}ms",
            listed.len(),
            started.elapsed().as_secs_f64() * 1000.0
        );
        self.sidebar.set_devices(&listed);
        self.listed_devices.replace(listed);
        self.sidebar.select(self.current.get().destination());
    }

    /// Opens the Settings window on `tab`.
    fn show_settings(&self, tab: Tab) {
        if let Some(settings) = self.settings.borrow().as_ref() {
            settings.present(tab);
        }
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
            }
        }
    }
}

/// Whether the tag name the user typed is refused, saying why: `|` is
/// the level separator of the paths other programs read from sidecars
/// (`lr:hierarchicalSubject`), and a control character (pasted text may
/// hide one) cannot be written to a sidecar at all, which is XML. A name
/// the library holds already, imported or brought back by an undo, may
/// have either.
fn refuse_typed_tag_name(notifications: &Notifications, name: &str) -> bool {
    let why = if name.contains('|') {
        "A tag name cannot hold “|”, which other programs read as a level."
    } else if name.chars().any(char::is_control) {
        "A tag name cannot hold control characters; the text pasted hides one."
    } else {
        return false;
    };
    notifications.show(why);
    true
}

/// The name a new folder takes until it is given one: "New folder", or
/// the first of "New folder 2", "New folder 3"… that none of `taken`, the
/// names beside it, is, whatever their case.
fn new_folder_name<'a>(taken: impl Iterator<Item = &'a str>) -> String {
    let taken: HashSet<String> = taken.map(str::to_lowercase).collect();
    let mut name = "New folder".to_owned();
    let mut number = 1;
    while taken.contains(&name.to_lowercase()) {
        number += 1;
        name = format!("New folder {number}");
    }
    name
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

/// Opens the viewer on an item of `view` when it is activated, or offers
/// to locate its original if it is missing.
fn open_on_activation(view: &TimelineView, navigation: Weak<Navigation>) {
    view.connect_item_activated(move |view, index| {
        if let Some(navigation) = navigation.upgrade() {
            let items = view.items();
            if !navigation.locate(&items, index as usize, view) {
                navigation.open(items, index as usize, Some(view), Opening::Item);
            }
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
    let weak = Rc::downgrade(navigation);
    view.set_drag_content(move |view| weak.upgrade()?.drag_content(view));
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
    devices: Option<Rc<dyn DeviceSource>>,
    origin: Option<glister_profiler::ProfileScope>,
) -> gtk::ApplicationWindow {
    build_with(
        app,
        source,
        people,
        devices,
        origin,
        Rc::new(video_player::preview),
        Sharing::portals(),
    )
}

/// The same, with the videos of the timeline's tiles played by `play`,
/// and what is shared handed as `sharing` says.
pub fn build_with(
    app: &gtk::Application,
    source: Rc<dyn LibrarySource>,
    people: Option<Rc<dyn PeopleSource>>,
    devices: Option<Rc<dyn DeviceSource>>,
    origin: Option<glister_profiler::ProfileScope>,
    play: Play,
    sharing: Sharing,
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
    // The card of "Export…" and "Shrink…", over everything else.
    let card = WindowCard::new();
    frame.add_pane(&card.scrim, Pane::Clear);
    frame.add_pane(
        &card.card,
        Pane::Frosted {
            corner_radius: window_card::CARD_RADIUS,
        },
    );
    let export_panel = ExportPanel::new(&card, source.clone(), &notifications);
    window.set_child(Some(&frame));

    // The timeline's items, which the other pages take theirs from.
    let items: Rc<RefCell<Vec<TimelineItem>>> = Rc::default();
    let collection = CollectionPage::new(source.clone(), top_inset);
    let collection_host = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    collection_host.append(&collection.widget);
    stack.add_named(&collection_host, Some(Page::Favourites.name()));
    let events_page = EventsPage::new(source.clone(), top_inset);
    stack.add_named(&events_page.widget, Some(Page::Events.name()));
    let photo_map = PhotoMap::new(HEADER_HEIGHT);
    stack.add_named(&photo_map.widget, Some(Page::Map.name()));
    let pages = context.as_ref().map(|context| {
        PeoplePages::new(
            Rc::clone(context),
            source.clone(),
            Rc::clone(&sidebar),
            Rc::clone(&items),
            top_inset,
            header.style_switch.clone().upcast(),
        )
    });
    let import = ImportPage::new(source.clone(), &notifications, top_inset as i32);
    stack.add_named(&import.widget, Some(Page::Import.name()));
    let folder_import = FolderImportPage::new(source.clone(), &notifications, top_inset as i32);
    stack.add_named(&folder_import.widget, Some(Page::FolderImport.name()));
    let duplicates = DuplicatesPage::new(source.clone(), top_inset as i32);
    stack.add_named(&duplicates.widget, Some(Page::Duplicates.name()));
    let preview = HoverPreview::new(source.clone(), play);
    let navigation = Rc::new_cyclic(|weak: &Weak<Navigation>| Navigation {
        stack: stack.clone(),
        back: header.back.clone(),
        title: header.title.clone(),
        actions: header.actions.clone(),
        view_controls: header.view_controls.clone(),
        timeline_controls: header.timeline_controls.clone(),
        style_switch: header.style_switch.clone(),
        sidebar: Rc::clone(&sidebar),
        people: pages.clone(),
        import: Rc::clone(&import),
        folder_import: Rc::clone(&folder_import),
        duplicates,
        settings: RefCell::default(),
        folder_import_as: Cell::new(Page::FolderImport),
        devices: devices.clone(),
        listed_devices: RefCell::default(),
        viewer: Rc::clone(&viewer),
        preview: Rc::clone(&preview),
        photos: view.clone(),
        items: Rc::clone(&items),
        trash: RefCell::default(),
        trash_size_reading: Cell::new(0),
        missing: RefCell::default(),
        heavy: RefCell::default(),
        shrinking: RefCell::default(),
        on_this_day: RefCell::default(),
        collection,
        events_page: Rc::clone(&events_page),
        events: RefCell::default(),
        photo_map: Rc::clone(&photo_map),
        spot: RefCell::default(),
        albums: RefCell::default(),
        tags: RefCell::default(),
        search_field: header.search.clone(),
        search: header.search.entry(),
        searched: RefCell::default(),
        selection: SelectionActions::new({
            let weak = weak.clone();
            move |action| {
                if let Some(navigation) = weak.upgrade() {
                    navigation.act(action);
                }
            }
        }),
        header: header.widget.clone().upcast(),
        main_menu: header.menu.clone(),
        sidebar_toggle: header.sidebar_toggle.clone(),
        content: pages_and_sidebar.clone().upcast(),
        return_focus: RefCell::default(),
        current: Cell::new(Page::Photos),
        history: RefCell::default(),
        enabled: Cell::new(false),
        source: source.clone(),
        notifications: notifications.clone(),
        date_mode: Rc::default(),
        card,
        export_panel,
        remove_location: Cell::new(true),
        remove_all_metadata: Cell::new(false),
        print_choices: Rc::default(),
        undo_history: RefCell::default(),
        last_place: Cell::default(),
        writes: Rc::default(),
        desktop: sharing.desktop,
        copies: sharing.copies,
    });
    window.insert_action_group(selection_actions::GROUP, Some(&navigation.selection.group));
    share::remove_old_copies(navigation.copies.clone());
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
            match navigation.current.get() {
                Page::Event(_) => navigation.rename_event(),
                Page::Album(_) => navigation.rename_album(),
                Page::Tag(_) => navigation.rename_tag(),
                _ => {}
            }
        }
    });
    let weak = Rc::downgrade(&navigation);
    navigation.collection.distance.connect_changed(move || {
        if let Some(navigation) = weak.upgrade()
            && let Page::Nearby(_) = navigation.current.get()
        {
            navigation.refresh_collection();
        }
    });
    let weak = Rc::downgrade(&navigation);
    photo_map.connect_spot(move |spot| {
        if let Some(navigation) = weak.upgrade() {
            navigation.open_spot(spot);
        }
    });
    let weak = Rc::downgrade(&navigation);
    events_page.connect_open(move |event| {
        if let Some(navigation) = weak.upgrade() {
            navigation.go(Page::Event(event));
        }
    });
    let weak = Rc::downgrade(&navigation);
    events_page.merge.connect_clicked(move |_| {
        if let Some(navigation) = weak.upgrade() {
            navigation.merge_events();
        }
    });
    let said = notifications.clone();
    navigation
        .collection
        .suggest_off
        .connect_clicked(move |_| said.show(SUGGESTIONS_OFF));
    let weak = Rc::downgrade(&navigation);
    navigation.collection.suggest.connect_clicked(move |_| {
        if let Some(navigation) = weak.upgrade()
            && let Page::Tag(tag) = navigation.current.get()
        {
            navigation.go(Page::TagSuggestions(tag));
        }
    });
    let weak = Rc::downgrade(&navigation);
    navigation
        .collection
        .accept_suggestions
        .connect_clicked(move |_| {
            if let Some(navigation) = weak.upgrade()
                && let Page::TagSuggestions(tag) = navigation.current.get()
            {
                let items = navigation.collection.timeline.selected_items();
                navigation.add_tag(Choice::Existing(tag), &items);
            }
        });
    let weak = Rc::downgrade(&navigation);
    navigation.collection.delete_tag.connect_clicked(move |_| {
        if let Some(navigation) = weak.upgrade()
            && let Page::Tag(tag) = navigation.current.get()
        {
            navigation.delete_tag(tag);
        }
    });
    let weak = Rc::downgrade(&navigation);
    navigation.collection.delete.connect_clicked(move |_| {
        if let Some(navigation) = weak.upgrade()
            && let Page::Album(album) = navigation.current.get()
        {
            navigation.delete_album(album);
        }
    });
    let weak = Rc::downgrade(&navigation);
    navigation.collection.save_search.connect_clicked(move |_| {
        if let Some(navigation) = weak.upgrade() {
            navigation.save_search();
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
    glib::spawn_future_local(navigation.read_tags());
    glib::spawn_future_local(navigation.read_trash());
    let weak_viewer = Rc::downgrade(&viewer);
    let weak = Rc::downgrade(&navigation);
    let weak_preview = Rc::downgrade(&preview);
    let settings = SettingsWindow::new(
        window.upcast_ref(),
        source.clone(),
        context.as_ref(),
        &notifications,
        move |on| {
            if let Some(preview) = weak_preview.upgrade() {
                preview.set_enabled(on);
            }
        },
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
        {
            let weak = Rc::downgrade(&navigation);
            move || {
                if let Some(navigation) = weak.upgrade() {
                    navigation.look_for_heavy();
                }
            }
        },
        {
            let weak = Rc::downgrade(&navigation);
            move |on| {
                if let Some(navigation) = weak.upgrade() {
                    navigation.remove_location.set(on);
                }
            }
        },
        {
            let weak = Rc::downgrade(&navigation);
            move |on| {
                if let Some(navigation) = weak.upgrade() {
                    navigation.remove_all_metadata.set(on);
                }
            }
        },
        {
            let weak = Rc::downgrade(&navigation);
            move |on| {
                if let Some(navigation) = weak.upgrade() {
                    navigation.collection.set_suggestions_enabled(on);
                    if !on {
                        // Back leads to the tag, not to its suggestions.
                        navigation
                            .history
                            .borrow_mut()
                            .retain(|page| !matches!(page, Page::TagSuggestions(_)));
                    }
                    // A tag under Settings follows: its header offers its
                    // suggestions or says they are off, and they close.
                    if let Page::Tag(tag) | Page::TagSuggestions(tag) = navigation.current.get() {
                        navigation.show(Page::Tag(tag));
                    }
                }
            }
        },
        {
            let weak = Rc::downgrade(&navigation);
            move |shown| {
                if let Some(navigation) = weak.upgrade() {
                    navigation.set_place_map(shown);
                }
            }
        },
    );
    navigation.settings.replace(Some(Rc::clone(&settings)));
    let weak = Rc::downgrade(&navigation);
    let open_settings = gio::ActionEntry::builder("settings")
        .activate(move |_: &gtk::ApplicationWindow, _, _| {
            if let Some(navigation) = weak.upgrade() {
                navigation.show_settings(Tab::Library);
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
                navigation.import(None, None);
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
                navigation.import(Some(ImportFrom::Folder(PathBuf::from(folder))), None);
            }
        })
        .build();
    let show_shortcuts = gio::ActionEntry::builder("shortcuts")
        .activate(|window: &gtk::ApplicationWindow, _, _| shortcuts::show(window.upcast_ref()))
        .build();
    let weak = Rc::downgrade(&navigation);
    let show_about = gio::ActionEntry::builder("about")
        .activate(move |_: &gtk::ApplicationWindow, _, _| {
            if let Some(navigation) = weak.upgrade() {
                navigation.show_settings(Tab::About);
            }
        })
        .build();
    window.add_action_entries([
        open_settings,
        open_import,
        import_folder,
        import_from,
        show_shortcuts,
        show_about,
    ]);
    let weak = Rc::downgrade(&navigation);
    import.connect_show_photos(move || {
        if let Some(navigation) = weak.upgrade() {
            navigation.go_top(Page::Photos);
        }
    });
    let weak = Rc::downgrade(&navigation);
    folder_import.connect_changed(move || {
        if let Some(navigation) = weak.upgrade() {
            navigation.import_changed();
        }
    });
    let weak = Rc::downgrade(&navigation);
    folder_import.connect_show_imported(move || {
        if let Some(navigation) = weak.upgrade() {
            // The pill offers it over the viewer too.
            navigation.viewer.close();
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
                navigation.open(photos, index, None, Opening::Faces);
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
    missing::follow(&window, &navigation);
    duplicates::follow(&navigation);
    on_this_day::follow_days(&window, &navigation);
    let weak = Rc::downgrade(&navigation);
    header.search.entry().connect_search_changed(move |_| {
        if let Some(navigation) = weak.upgrade() {
            navigation.search_changed();
        }
    });
    let weak = Rc::downgrade(&navigation);
    header.search.entry().connect_stop_search(move |_| {
        if let Some(navigation) = weak.upgrade() {
            navigation.stop_search();
        }
    });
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
    navigation.selection.rotate.connect_clicked(move |turn| {
        if let Some(navigation) = weak.upgrade() {
            navigation.rotate_shown(turn);
        }
    });
    let weak = Rc::downgrade(&navigation);
    navigation.selection.rotate.connect_crop(move || {
        if let Some(navigation) = weak.upgrade() {
            navigation.crop_shown();
        }
    });
    let weak = Rc::downgrade(&navigation);
    viewer.connect_crop(move |id, crop| {
        if let Some(navigation) = weak.upgrade() {
            navigation.edit(id, Edit::Crop(crop));
        }
    });
    let weak = Rc::downgrade(&navigation);
    viewer.connect_red_eyes(move |id, eyes| {
        if let Some(navigation) = weak.upgrade() {
            navigation.edit(id, Edit::RedEyes(eyes));
        }
    });
    let weak = Rc::downgrade(&navigation);
    viewer.connect_rotate(move |item, turn| {
        if let Some(navigation) = weak.upgrade() {
            navigation.rotate(vec![item], turn);
        }
    });
    let (stored, reverted) = (Rc::downgrade(&navigation), Rc::downgrade(&navigation));
    viewer.connect_edit(
        move |id, colours| {
            if let Some(navigation) = stored.upgrade() {
                navigation.edit(id, Edit::Colours(colours));
            }
        },
        move |id| {
            if let Some(navigation) = reverted.upgrade() {
                navigation.edit(id, Edit::Revert);
            }
        },
    );
    let weak = Rc::downgrade(&navigation);
    viewer.connect_trim(move |id, file, kept| {
        if let Some(navigation) = weak.upgrade() {
            navigation.edit_videos(vec![id], VideoEdit::Trim { file, kept });
        }
    });
    let weak = Rc::downgrade(&navigation);
    viewer.connect_change_date(move |item| {
        if let Some(navigation) = weak.upgrade() {
            navigation.change_dates(vec![item]);
        }
    });
    let weak = Rc::downgrade(&navigation);
    viewer.connect_add(move |item, action, anchor| {
        let navigation = weak.upgrade()?;
        match action {
            Action::AddToAlbum => Some(navigation.choose_album(vec![item], anchor)),
            Action::AddTag => Some(navigation.choose_tag(vec![item], anchor)),
            _ => None,
        }
    });
    let weak = Rc::downgrade(&navigation);
    viewer.connect_share(move |item, share| {
        if let Some(navigation) = weak.upgrade() {
            navigation.share(share, vec![item]);
        }
    });
    let weak = Rc::downgrade(&navigation);
    viewer.connect_drag(move |item| weak.upgrade()?.content(&[item]));
    let weak = Rc::downgrade(&navigation);
    viewer.connect_closing(move || {
        if let Some(navigation) = weak.upgrade() {
            navigation.viewer_closing();
        }
    });
    // Files dropped from another application are offered for import, for
    // the album or the tag shown when one is. A
    // drag that started in Glister holds library originals or copies of
    // them, and the viewer covers the import page: both are refused. So
    // are files held among the sidebar's albums and tags but over none of
    // their rows, which take them first: dropped a few pixels off a row,
    // they would be imported without its album or its tag (#147).
    let files = gtk::DropTarget::new(gdk::FileList::static_type(), gdk::DragAction::COPY);
    let action_at = {
        let (window, sidebar) = (window.downgrade(), Rc::downgrade(&sidebar));
        move |x: f64, y: f64| match (window.upgrade(), sidebar.upgrade()) {
            (Some(window), Some(sidebar)) if sidebar.among_albums_and_tags(&window, x, y) => {
                gdk::DragAction::empty()
            }
            _ => gdk::DragAction::COPY,
        }
    };
    let at = action_at.clone();
    files.connect_enter(move |_, x, y| at(x, y));
    let at = action_at.clone();
    files.connect_motion(move |_, x, y| at(x, y));
    let weak = Rc::downgrade(&navigation);
    files.connect_accept(move |_, drop| {
        drop.drag().is_none()
            && drop.formats().contains_type(gdk::FileList::static_type())
            && weak
                .upgrade()
                .is_some_and(|navigation| !navigation.viewer.is_open())
    });
    let weak = Rc::downgrade(&navigation);
    let (over, rows) = (window.downgrade(), Rc::downgrade(&sidebar));
    files.connect_drop(move |_, files, x, y| {
        match (weak.upgrade(), files.get::<gdk::FileList>()) {
            (Some(navigation), Ok(files)) if !action_at(x, y).is_empty() => {
                glister_profiler::profile!("window: files dropped");
                // Over the sidebar they are not on the page's photos.
                let in_sidebar = match (over.upgrade(), rows.upgrade()) {
                    (Some(window), Some(sidebar)) => sidebar.holds(&window, x, y),
                    _ => false,
                };
                let then = navigation.then_add_here().filter(|_| !in_sidebar);
                navigation.import_file_list(&files, then);
                true
            }
            _ => false,
        }
    });
    window.add_controller(files);
    // The window's shortcuts ([`shortcuts::SECTIONS`]).
    for scope in [Scope::Window, Scope::WindowAfterFocus] {
        let weak = Rc::downgrade(&navigation);
        window.add_controller(shortcuts::controller(scope, move |command| {
            weak.upgrade()
                .is_some_and(|navigation| navigation.shortcut(command))
        }));
    }
    let weak = Rc::downgrade(&navigation);
    sidebar.connect_files_dropped(move |destination, files| {
        if let Some(navigation) = weak.upgrade() {
            glister_profiler::profile!("sidebar: files dropped on an album or a tag");
            // Never imported without where they were dropped: its row
            // may outlive it by a moment.
            match navigation.then_add(destination) {
                Some(then) => navigation.import_file_list(files, Some(then)),
                None => navigation
                    .notifications
                    .show("That album or tag is gone: nothing was imported."),
            }
        }
    });
    let weak = Rc::downgrade(&navigation);
    sidebar.connect_moved(move |dragged, place| {
        if let Some(navigation) = weak.upgrade() {
            navigation.sidebar_moved(dragged, place);
        }
    });
    let weak = Rc::downgrade(&navigation);
    sidebar.connect_chosen(move |choice| {
        if let Some(navigation) = weak.upgrade() {
            match choice {
                RowChoice::Delete(Destination::Album(album)) => navigation.delete_album(album),
                RowChoice::Delete(Destination::Tag(tag)) => navigation.delete_tag(tag),
                RowChoice::Delete(_) => {}
                RowChoice::Rename(folder) => navigation.name_album_folder(folder),
                RowChoice::Ungroup(folder) => navigation.ungroup_album_folder(&folder),
            }
        }
    });
    let weak = Rc::downgrade(&navigation);
    sidebar.connect_eject(move |device| {
        if let Some(navigation) = weak.upgrade() {
            navigation.eject_device(device);
        }
    });
    let weak = Rc::downgrade(&navigation);
    sidebar.connect_activated(move |destination| {
        if let Some(navigation) = weak.upgrade() {
            match destination {
                Destination::Photos => navigation.go_top(Page::Photos),
                Destination::Events => navigation.go_top(Page::Events),
                Destination::Map => navigation.go_top(Page::Map),
                Destination::Favourites => navigation.go_top(Page::Favourites),
                Destination::Videos => navigation.go_top(Page::Videos),
                Destination::OnThisDay => navigation.go_top(Page::OnThisDay),
                Destination::RecentlyImported => navigation.go_top(Page::RecentlyImported),
                Destination::FolderImport => navigation.go_top(Page::FolderImport),
                Destination::NoDate => navigation.go_top(Page::NoDate),
                Destination::HeavyPictures => {
                    navigation.go_top(Page::HeavyPictures);
                    navigation.look_for_heavy();
                }
                Destination::HeavyVideos => {
                    navigation.go_top(Page::HeavyVideos);
                    navigation.look_for_heavy();
                }
                Destination::Missing => {
                    navigation.go_top(Page::Missing);
                    navigation.look_for_missing();
                }
                Destination::Duplicates => navigation.open_duplicates(),
                Destination::Hidden => navigation.go_top(Page::Hidden),
                Destination::Trash => navigation.go_top(Page::Trash),
                Destination::Album(album) => navigation.go_top(Page::Album(album)),
                Destination::NewAlbum => navigation.new_album(),
                Destination::Tag(tag) => navigation.go_top(Page::Tag(tag)),
                Destination::People => navigation.go_top(Page::People),
                Destination::Device(device) => navigation.import_device(device),
            }
        }
    });
    for view in &timelines {
        view.set_style(DEFAULT_STYLE);
        view.set_hover_preview(&preview);
        // A screen reader names the timeline as the header titles its page.
        view.update_relation(&[gtk::accessible::Relation::LabelledBy(&[header
            .title
            .upcast_ref()])]);
    }
    // A preview plays only in the window with the focus.
    window.connect_is_active_notify(move |window| {
        if !window.is_active() {
            preview.stop();
        }
    });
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
    // Tags and places over the pictures: as last chosen once that is
    // read, then as the main menu's two entries say, which are remembered.
    {
        let option = |name: &str| {
            let action = gio::SimpleAction::new_stateful(name, None, &false.to_variant());
            window.add_action(&action);
            action
        };
        let (tags, places) = (option("show-tags"), option("show-places"));
        let (timelines, source) = (timelines.clone(), source.clone());
        let notifications = notifications.clone();
        glib::spawn_future_local(async move {
            let stored = match source.grid_labels().await {
                Ok(labels) => labels,
                Err(error) => {
                    notifications.show(&error);
                    GridLabels::default()
                }
            };
            tags.set_state(&stored.tags.to_variant());
            places.set_state(&stored.places.to_variant());
            for view in &timelines {
                view.set_labels(stored);
            }
            let stored = Rc::new(Cell::new(stored));
            let on = |action: &gio::SimpleAction| {
                action.state().and_then(|state| state.get::<bool>()) == Some(true)
            };
            for option in [&tags, &places] {
                let (tags, places) = (tags.clone(), places.clone());
                let (timelines, source) = (timelines.clone(), source.clone());
                let (stored, notifications) = (Rc::clone(&stored), notifications.clone());
                option.connect_activate(move |option, _| {
                    option.set_state(&(!on(option)).to_variant());
                    let labels = GridLabels {
                        tags: on(&tags),
                        places: on(&places),
                    };
                    for view in &timelines {
                        view.set_labels(labels);
                    }
                    if stored.replace(labels) != labels {
                        let write = source.set_grid_labels(labels);
                        let notifications = notifications.clone();
                        glib::spawn_future_local(async move {
                            if let Err(error) = write.await {
                                notifications.show(&error);
                            }
                        });
                    }
                });
            }
        });
    }
    let people = navigation.people.as_ref().map(Rc::downgrade);
    header.tile_size.connect_value_changed(move |scale| {
        for view in &timelines {
            view.set_tile_size(scale.value() as f32);
        }
        if let Some(people) = people.as_ref().and_then(|people| people.upgrade()) {
            people.set_tile_size(scale.value());
        }
    });
    stack.add_controller(size_by_scrolling(&header.tile_size));
    let sidebar_widget = sidebar.widget.clone();
    header.sidebar_toggle.connect_toggled(move |toggle| {
        sidebar_widget.set_visible(toggle.is_active());
    });
    // The devices are listed once the window is up: asking the system
    // for them takes a few round trips to its volume monitors.
    if let Some(devices) = devices {
        let weak = Rc::downgrade(&navigation);
        glib::idle_add_local_full(glib::Priority::LOW, move || {
            let changed = weak.clone();
            devices.connect_changed(Box::new(move || {
                if let Some(navigation) = changed.upgrade() {
                    navigation.devices_changed();
                }
            }));
            if let Some(navigation) = weak.upgrade() {
                navigation.devices_changed();
            }
            glib::ControlFlow::Break
        });
    }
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
        // Missing originals are looked for again when items come or go.
        let mut looked_for = None;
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
                // Imports, dates and relinks change the groups.
                navigation.look_for_duplicates(false);
                // Not each second while an import adds files, which are
                // never missing: once it is done.
                if looked_for != Some(count) && !navigation.folder_import.importing() {
                    looked_for = Some(count);
                    navigation.look_for_missing();
                }
                // Once, when the library opens.
                if first {
                    navigation.look_for_changed_files();
                }
                // Imports, replacements and the indexer's facts change
                // which photos and videos are heavy.
                navigation.look_for_heavy();
                // An import may have brought tags.
                glib::spawn_future_local(navigation.read_tags());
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
    settings: &Rc<SettingsWindow>,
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
        pages.show_status();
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

/// How far a touchpad scrolls, in pixels, for one step of the thumbnails'
/// size: about what a wheel notch scrolls a page.
const SCROLL_PER_SIZE_STEP: f64 = 50.0;

/// Ctrl + scroll over a page sizes its thumbnails as `slider` does, a
/// step a wheel notch, larger upwards: on a page that shows the slider.
/// It comes before the page scrolls, which it then does not.
fn size_by_scrolling(slider: &gtk::Scale) -> gtk::EventControllerScroll {
    let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
    scroll.set_propagation_phase(gtk::PropagationPhase::Capture);
    let pending = Rc::new(Cell::new(0.0));
    let ended = Rc::clone(&pending);
    scroll.connect_scroll_end(move |_| ended.set(0.0));
    let slider = slider.downgrade();
    scroll.connect_scroll(move |scroll, _, dy| {
        let Some(slider) = slider.upgrade() else {
            return glib::Propagation::Proceed;
        };
        let ctrl = scroll
            .current_event_state()
            .contains(gtk::gdk::ModifierType::CONTROL_MASK);
        let notches = match scroll.unit() {
            gtk::gdk::ScrollUnit::Surface => dy / SCROLL_PER_SIZE_STEP,
            _ => dy,
        };
        size_by_notches(&slider, &pending, ctrl, notches)
    });
    scroll
}

/// Moves `slider` a step for each whole notch scrolled with Ctrl held, up
/// for larger, when it shows; `pending` keeps the fraction of a notch a
/// touchpad or a fine wheel leaves, for the next scroll.
pub(crate) fn size_by_notches(
    slider: &gtk::Scale,
    pending: &Cell<f64>,
    ctrl: bool,
    notches: f64,
) -> glib::Propagation {
    if !ctrl || !slider.is_mapped() || !slider.is_sensitive() {
        return glib::Propagation::Proceed;
    }
    let total = pending.get() - notches;
    let whole = total.trunc();
    pending.set(total - whole);
    if whole != 0.0 {
        slider.set_value(slider.value() + whole * crate::header::TILE_SIZE_STEP);
    }
    glib::Propagation::Stop
}
