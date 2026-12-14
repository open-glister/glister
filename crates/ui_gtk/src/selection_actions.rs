// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! What can be done with the selection of the timeline shown: one list,
//! [`Action::ALL`], which feeds both the header (while something is
//! selected) and the pictures' context menu. The menu's sections: open
//! and show the pictures (open, open with, show in the folder or in the
//! library, show those taken nearby, play a slideshow, select); file them (favourites, albums,
//! tags, the event's cover or a new event); change them (the date, the
//! place, a photo's file, the thumbnails, shrinking heavy ones); send them out
//! (copy the originals, export copies, send by email, print, set as
//! wallpaper: [`crate::share`]); put them away (hide or show again, move
//! to the Trash or, in the Trash, restore or delete for good, remove from
//! the library those whose original is missing). The faces of a photo are
//! the header's only, and so are the buttons that rotate the selected
//! photos and videos and crop a photo ([`RotateButtons`]), before the
//! faces and the heart.
//!
//! Each action is a window action, `selection.<name>`, enabled while it
//! applies to the selection: the menu hides the others, and so does the
//! header; the ways to share sit together under the header's Share menu,
//! and adding to an album or a tag under its Add menu.
//! To add an action: a variant here, with its name, label, place
//! in the header and when it applies, then what it does in the main
//! window (`Navigation::act`).

use std::rc::Rc;

use gtk::{gio, glib, prelude::*};

use crate::{
    header::RotateButtons,
    header_actions::HeaderItem,
    share::Share,
    shortcuts::{self, Command},
    source::{MediaKind, TimelineItem},
};

/// The window's action group these live in.
pub const GROUP: &str = "selection";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Open,
    /// The file manager, on the picture's file.
    ShowInFolder,
    /// Photos, on the picture, among those of its day.
    ShowInLibrary,
    /// The pictures taken near the picture ([`crate::nearby`]).
    ShowNearby,
    Faces,
    Slideshow,
    ChangeDate,
    /// Where the items were taken, set by hand.
    SetPlace,
    ReplaceWith,
    Print,
    Share(Share),
    AddFavourite,
    RemoveFavourite,
    Hide,
    Unhide,
    SetEventCover,
    MoveToNewEvent,
    AddToAlbum,
    RemoveFromAlbum,
    AddTag,
    RemoveTag,
    MoveToTrash,
    Restore,
    DeleteForGood,
    RemoveFromLibrary,
    Shrink,
    RebuildThumbnails,
    SelectAll,
    SelectNone,
}

/// How the header shows an action while something is selected.
#[derive(PartialEq)]
enum InHeader {
    No,
    /// A button with the action's label; it folds into "More actions"
    /// when the header is too narrow.
    Label,
    /// An icon with the header's label as tooltip, always shown.
    Icon(&'static str),
    /// In the Share menu, whose button, among those with a label, shows
    /// while one of them applies: while exporting does.
    Share,
    /// In the Add menu, whose button, among those with a label, shows
    /// while one of them applies.
    Add,
}

/// The selection an action may apply to.
pub struct Selected {
    /// How many items are selected.
    pub count: usize,
    /// How many of the selected items are photos.
    pub photos: usize,
    /// How many items the timeline shows.
    pub total: usize,
    /// The selected item, while exactly one is.
    pub single: Option<TimelineItem>,
    /// How many of the selected items are favourites.
    pub favourites: usize,
    /// How many of the selected items are hidden.
    pub hidden: usize,
    /// Whether the timeline shown is Photos, the whole library.
    pub library: bool,
    /// Whether the timeline shown is an event's.
    pub event: bool,
    /// Whether the timeline shown is an album's made by hand: a smart
    /// album's pictures never leave it by hand.
    pub album: bool,
    /// Whether the timeline shown is a tag's.
    pub tag: bool,
    /// Whether the timeline shown is the Trash.
    pub trash: bool,
    /// Whether the timeline shown is Missing files.
    pub missing: bool,
    /// Whether the timeline shown is Heavy pictures or Heavy videos, and
    /// nothing is being shrunk.
    pub heavy: bool,
    /// Whether a heavy item is selected in another timeline, and nothing
    /// is being shrunk: the menu offers to shrink it, the header does not.
    pub heavy_elsewhere: bool,
    /// How many of the selected items' originals are missing.
    pub originals_missing: usize,
    /// Whether People is on.
    pub people: bool,
}

impl Action {
    /// Every action, in the menu's order; the header keeps it.
    pub const ALL: [Action; 33] = [
        Action::Open,
        Action::Share(Share::OpenWith),
        Action::ShowInFolder,
        Action::ShowInLibrary,
        Action::ShowNearby,
        Action::Faces,
        Action::Slideshow,
        Action::SelectAll,
        Action::SelectNone,
        Action::AddFavourite,
        Action::RemoveFavourite,
        Action::AddToAlbum,
        Action::RemoveFromAlbum,
        Action::AddTag,
        Action::RemoveTag,
        Action::SetEventCover,
        Action::MoveToNewEvent,
        Action::ChangeDate,
        Action::SetPlace,
        Action::ReplaceWith,
        Action::RebuildThumbnails,
        Action::Shrink,
        Action::Share(Share::Copy),
        Action::Share(Share::Export),
        Action::Share(Share::Email),
        Action::Print,
        Action::Share(Share::Wallpaper),
        Action::Hide,
        Action::Unhide,
        Action::MoveToTrash,
        Action::Restore,
        Action::DeleteForGood,
        Action::RemoveFromLibrary,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Action::Open => "open",
            Action::ShowInFolder => "show-in-folder",
            Action::ShowInLibrary => "show-in-library",
            Action::ShowNearby => "show-nearby",
            Action::Faces => "faces",
            Action::Slideshow => "slideshow",
            Action::ChangeDate => "change-date",
            Action::SetPlace => "set-place",
            Action::ReplaceWith => "replace-with",
            Action::Print => "print",
            Action::Share(share) => share.name(),
            Action::AddFavourite => "add-favourite",
            Action::RemoveFavourite => "remove-favourite",
            Action::Hide => "hide",
            Action::Unhide => "unhide",
            Action::SetEventCover => "set-event-cover",
            Action::MoveToNewEvent => "move-to-new-event",
            Action::AddToAlbum => "add-to-album",
            Action::RemoveFromAlbum => "remove-from-album",
            Action::AddTag => "add-tag",
            Action::RemoveTag => "remove-tag",
            Action::MoveToTrash => "move-to-trash",
            Action::Restore => "restore",
            Action::DeleteForGood => "delete-for-good",
            Action::RemoveFromLibrary => "remove-from-library",
            Action::Shrink => "shrink",
            Action::RebuildThumbnails => "rebuild-thumbnails",
            Action::SelectAll => "select-all",
            Action::SelectNone => "select-none",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Action::Open => "Open",
            Action::ShowInFolder => "Show in folder",
            Action::ShowInLibrary => "Show in library",
            Action::ShowNearby => "Show pictures nearby",
            Action::Faces => "Faces in this photo…",
            Action::Slideshow => "Slideshow",
            Action::ChangeDate => "Change date…",
            Action::SetPlace => "Set place…",
            Action::ReplaceWith => "Replace with…",
            Action::Print => "Print…",
            Action::Share(share) => share.label(),
            Action::AddFavourite => "Add to favourites",
            Action::RemoveFavourite => "Remove from favourites",
            Action::Hide => "Hide",
            Action::Unhide => "Unhide",
            Action::SetEventCover => "Set as event cover",
            Action::MoveToNewEvent => "Move to new event",
            Action::AddToAlbum => "Add to album…",
            Action::RemoveFromAlbum => "Remove from album",
            Action::AddTag => "Add tag…",
            Action::RemoveTag => "Remove tag",
            Action::MoveToTrash => "Move to Trash",
            Action::Restore => "Restore",
            Action::DeleteForGood => "Delete permanently…",
            Action::RemoveFromLibrary => "Remove from library…",
            Action::Shrink => "Shrink…",
            Action::RebuildThumbnails => "Rebuild thumbnails",
            Action::SelectAll => "Select all",
            Action::SelectNone => "Select none",
        }
    }

    /// The action's label in the header, as a tooltip or in its Add menu.
    fn header_label(self) -> &'static str {
        match self {
            Action::Faces => "Faces in this photo",
            Action::AddToAlbum => "To album…",
            Action::AddTag => "Tag…",
            _ => self.label(),
        }
    }

    /// The menu's section: opening and showing the pictures, filing
    /// them, changing them, sending them out, then putting them away.
    fn section(self) -> u8 {
        match self {
            Action::Open
            | Action::Share(Share::OpenWith)
            | Action::ShowInFolder
            | Action::ShowInLibrary
            | Action::ShowNearby
            | Action::Faces
            | Action::Slideshow
            | Action::SelectAll
            | Action::SelectNone => 0,
            Action::AddFavourite
            | Action::RemoveFavourite
            | Action::AddToAlbum
            | Action::RemoveFromAlbum
            | Action::AddTag
            | Action::RemoveTag
            | Action::SetEventCover
            | Action::MoveToNewEvent => 1,
            Action::ChangeDate
            | Action::SetPlace
            | Action::ReplaceWith
            | Action::RebuildThumbnails
            | Action::Shrink => 2,
            Action::Share(_) | Action::Print => 3,
            Action::Hide
            | Action::Unhide
            | Action::MoveToTrash
            | Action::Restore
            | Action::DeleteForGood
            | Action::RemoveFromLibrary => 4,
        }
    }

    /// Whether the pictures' menu offers it. A photo's faces are the
    /// header's and the viewer's.
    fn in_menu(self) -> bool {
        self != Action::Faces
    }

    /// Whether it acts on the selection itself: its icon comes first in
    /// the header, next to the count.
    fn on_selection(self) -> bool {
        matches!(self, Action::SelectAll | Action::SelectNone)
    }

    /// Shown in the danger colour: it deletes, or takes the items out of
    /// where the user put them. Moving to the Trash is not: the Trash
    /// gives the items back, and its icon says what it does.
    fn is_destructive(self) -> bool {
        matches!(
            self,
            Action::RemoveFromAlbum
                | Action::RemoveTag
                | Action::DeleteForGood
                | Action::RemoveFromLibrary
        )
    }

    /// The header's label while its own does not fit, its icon telling
    /// what it is about.
    fn short_label(self) -> Option<&'static str> {
        match self {
            Action::ChangeDate => Some("Date…"),
            Action::RemoveFromAlbum | Action::RemoveTag => Some("Remove"),
            _ => None,
        }
    }

    /// The header's linked group of the actions that file or change the
    /// items, in its order: the date, Share, Add and Remove.
    const FILING: [Action; 8] = [
        Action::ChangeDate,
        Action::Share(Share::Export),
        Action::Share(Share::Email),
        Action::Share(Share::Wallpaper),
        Action::AddToAlbum,
        Action::AddTag,
        Action::RemoveFromAlbum,
        Action::RemoveTag,
    ];

    /// In the header's Add menu: adding to an album or a tag.
    pub fn adds(self) -> bool {
        self.in_header() == InHeader::Add
    }

    /// In [`Self::FILING`].
    fn files(self) -> bool {
        Self::FILING.contains(&self)
    }

    /// The icon before the header's label, for those it helps tell apart.
    fn icon(self) -> Option<&'static str> {
        match self {
            Action::ChangeDate => Some("x-office-calendar-symbolic"),
            Action::RemoveFromAlbum | Action::RemoveTag => Some("list-remove-symbolic"),
            _ => None,
        }
    }

    /// The favourite's heart shows the state: outlined until every
    /// selected item is a favourite, then filled.
    fn in_header(self) -> InHeader {
        match self {
            Action::ChangeDate
            | Action::RemoveFromAlbum
            | Action::RemoveTag
            | Action::Restore
            | Action::DeleteForGood
            | Action::RemoveFromLibrary
            | Action::Shrink => InHeader::Label,
            Action::AddToAlbum | Action::AddTag => InHeader::Add,
            // The viewer's faces toggle shows the same icon.
            Action::Faces => InHeader::Icon("auth-face-symbolic"),
            // A double click opens a picture; the menu offers it too.
            Action::Open => InHeader::No,
            Action::AddFavourite => InHeader::Icon("glister-heart-outline-symbolic"),
            Action::RemoveFavourite => InHeader::Icon("glister-heart-filled-symbolic"),
            Action::MoveToTrash => InHeader::Icon("user-trash-symbolic"),
            // The header stays uncrowded: the menu, F5 and the viewer's
            // header offer it.
            Action::Slideshow | Action::SelectAll => InHeader::No,
            // The header stays uncrowded: the menu offers them.
            Action::SetPlace
            | Action::Hide
            | Action::Unhide
            | Action::ShowInFolder
            | Action::ShowInLibrary
            | Action::ShowNearby
            | Action::SetEventCover
            | Action::MoveToNewEvent
            | Action::ReplaceWith
            | Action::Print
            | Action::RebuildThumbnails => InHeader::No,
            Action::SelectNone => InHeader::Icon("window-close-symbolic"),
            Action::Share(way) if way.in_share_menu() => InHeader::Share,
            // Not sharing: the menu offers them, and Ctrl+C copies.
            Action::Share(_) => InHeader::No,
        }
    }

    /// The window's shortcut for the action, which the menu shows.
    pub fn accel(self) -> Option<&'static str> {
        let command = match self {
            Action::Slideshow => Command::Slideshow,
            Action::ChangeDate => Command::ChangeDate,
            Action::SetPlace => Command::SetPlace,
            Action::Print => Command::Print,
            Action::Share(share) => return share.accel(),
            Action::AddFavourite | Action::RemoveFavourite => Command::Favourite,
            Action::AddTag => Command::AddTag,
            Action::MoveToTrash | Action::DeleteForGood => Command::Delete,
            Action::SelectAll => Command::SelectAll,
            Action::SelectNone => Command::SelectNone,
            _ => return None,
        };
        shortcuts::accel(command)
    }

    /// Whether the action applies to `selected`. In the Trash, a picture
    /// can only be opened, restored or deleted for good. A slideshow plays
    /// the selection, or the whole view when one item at most is selected,
    /// so it applies without a selection. Sharing and printing need every
    /// selected item's original; printing, a photo among them. Exporting
    /// does not: it reports the originals it cannot read.
    pub fn applies(self, selected: &Selected) -> bool {
        let organised = selected.count > 0 && !selected.trash;
        let trashed = selected.count > 0 && selected.trash;
        match self {
            Action::Open => selected.single.is_some(),
            // One file, there to be shown; the Trash keeps files in place.
            Action::ShowInFolder => selected.single.is_some() && selected.originals_missing == 0,
            // One picture Photos shows, seen from elsewhere.
            Action::ShowInLibrary => {
                selected.single.is_some()
                    && !selected.library
                    && !selected.trash
                    && selected.hidden == 0
            }
            // One picture with a position, among those the timeline shows:
            // its page leaves the hidden ones out, as the timeline does.
            Action::ShowNearby => {
                !selected.trash
                    && selected
                        .single
                        .as_ref()
                        .is_some_and(|item| item.located && !item.hidden)
            }
            Action::Faces => {
                selected.people
                    && !selected.trash
                    && selected
                        .single
                        .as_ref()
                        .is_some_and(|item| item.kind == MediaKind::Photo)
            }
            Action::Slideshow => selected.total > 0 && !selected.trash,
            Action::ChangeDate | Action::SetPlace => organised,
            Action::Print => organised && selected.photos > 0 && selected.originals_missing == 0,
            // A photo's file, there to be replaced.
            Action::ReplaceWith => {
                !selected.trash
                    && selected.originals_missing == 0
                    && selected
                        .single
                        .as_ref()
                        .is_some_and(|item| item.kind == MediaKind::Photo)
            }
            Action::Share(Share::Export) => organised,
            Action::Share(share) => {
                organised
                    && selected.originals_missing == 0
                    && share.applies(selected.count, selected.single.as_ref())
            }
            Action::AddFavourite => organised && selected.favourites < selected.count,
            Action::RemoveFavourite => organised && selected.favourites == selected.count,
            // A selection of both, as a search finds, offers both.
            Action::Hide => organised && selected.hidden < selected.count,
            Action::Unhide => organised && selected.hidden > 0,
            Action::AddToAlbum | Action::AddTag | Action::MoveToTrash => organised,
            Action::SetEventCover => selected.event && !selected.trash && selected.single.is_some(),
            // Some of the event's pictures: the rest stays.
            Action::MoveToNewEvent => {
                organised && selected.event && selected.count < selected.total
            }
            Action::RemoveFromAlbum => organised && selected.album,
            Action::RemoveTag => organised && selected.tag,
            Action::Restore | Action::DeleteForGood => trashed,
            // Only in Missing files: the library then checks each file.
            Action::RemoveFromLibrary => organised && selected.missing,
            // Heavy items, one run at a time.
            Action::Shrink => organised && (selected.heavy || selected.heavy_elsewhere),
            // Made from the originals: one at least must be there.
            Action::RebuildThumbnails => organised && selected.originals_missing < selected.count,
            Action::SelectAll => selected.count < selected.total,
            Action::SelectNone => selected.count > 0,
        }
    }
}

/// The header's Add menu's button: the selection's, and the viewer's.
pub fn add_button() -> gtk::Button {
    crate::header_actions::menu_button(None, "Add")
}

/// The header's Add menu, its entries running the actions of `group`
/// named as [`Action::name`]: the selection's, or the viewer's.
pub fn add_menu(group: &str) -> gio::Menu {
    let menu = gio::Menu::new();
    for action in Action::ALL.into_iter().filter(|action| action.adds()) {
        let detailed = format!("{group}.{}", action.name());
        let entry = gio::MenuItem::new(Some(action.header_label()), Some(&detailed));
        if let Some(accel) = action.accel() {
            entry.set_attribute_value("accel", Some(&accel.to_variant()));
        }
        menu.append_item(&entry);
    }
    menu
}

/// The actions, the menu and the header items, for one window.
pub struct SelectionActions {
    pub group: gio::SimpleActionGroup,
    pub menu: gio::Menu,
    actions: Vec<(Action, gio::SimpleAction)>,
    /// "3 selected".
    count: gtk::Label,
    /// The header's buttons, by action; the Share and Add menus' under
    /// each of their actions.
    buttons: Vec<(Action, gtk::Button)>,
    /// The header's buttons that file or change the items, linked: the
    /// date, Share, Add and Remove.
    filing: crate::header_actions::LinkedGroup,
    /// Rotate the selected photos, or crop the one selected; shown while
    /// a photo is selected out of the Trash and Missing files.
    pub rotate: RotateButtons,
}

impl SelectionActions {
    /// The actions, which run `act`; none applies until [`Self::update`].
    pub fn new(act: impl Fn(Action) + 'static) -> Self {
        let act = Rc::new(act);
        let group = gio::SimpleActionGroup::new();
        let menu = gio::Menu::new();
        let mut section = gio::Menu::new();
        let mut actions = Vec::new();
        let mut buttons = Vec::new();
        // The header's Share menu, in its own order and two sections, as
        // the viewer's.
        let share_menu = gio::Menu::new();
        let share_sections = [gio::Menu::new(), gio::Menu::new()];
        for share_section in &share_sections {
            share_menu.append_section(None, share_section);
        }
        for way in Share::ALL.into_iter().filter(|way| way.in_share_menu()) {
            let entry =
                gio::MenuItem::new(Some(way.label()), Some(&format!("{GROUP}.{}", way.name())));
            entry.set_attribute_value("hidden-when", Some(&"action-disabled".to_variant()));
            if let Some(accel) = way.accel() {
                entry.set_attribute_value("accel", Some(&accel.to_variant()));
            }
            share_sections[usize::from(way.section())].append_item(&entry);
        }
        // The header's Add menu's button.
        let add = add_button();
        let entries = add_menu(GROUP);
        add.connect_clicked(move |button| {
            crate::share::popup_menu(entries.upcast_ref(), button);
        });
        add.set_visible(false);
        // The header's Share menu's button, shown while one of its actions
        // applies.
        let share = crate::share::share_button();
        let entries = share_menu.clone();
        share.connect_clicked(move |button| {
            crate::share::popup_menu(entries.upcast_ref(), button);
        });
        share.set_visible(false);
        let mut last_section = None;
        for action in Action::ALL {
            let simple = gio::SimpleAction::new(action.name(), None);
            simple.set_enabled(false);
            let act = Rc::clone(&act);
            simple.connect_activate(move |_, _| act(action));
            group.add_action(&simple);
            actions.push((action, simple));

            let detailed = format!("{GROUP}.{}", action.name());
            let item = gio::MenuItem::new(Some(action.label()), Some(&detailed));
            item.set_attribute_value("hidden-when", Some(&"action-disabled".to_variant()));
            if let Some(accel) = action.accel() {
                item.set_attribute_value("accel", Some(&accel.to_variant()));
            }
            if action.in_menu() {
                if last_section.is_some_and(|last| last != action.section()) {
                    menu.append_section(None, &section);
                    section = gio::Menu::new();
                }
                last_section = Some(action.section());
                section.append_item(&item);
            }

            let button = match action.in_header() {
                InHeader::No => continue,
                InHeader::Share => {
                    buttons.push((action, share.clone()));
                    continue;
                }
                InHeader::Add => {
                    buttons.push((action, add.clone()));
                    continue;
                }
                InHeader::Label => {
                    let button = match (action.icon(), action.short_label()) {
                        (Some(icon), Some(short)) => {
                            crate::header_actions::fitting_icon_button(icon, action.label(), short)
                        }
                        (Some(icon), None) => {
                            crate::header_actions::icon_button(icon, action.label())
                        }
                        (None, _) => gtk::Button::with_label(action.label()),
                    };
                    if action.is_destructive() {
                        button.add_css_class("destructive-action");
                    }
                    button
                }
                InHeader::Icon(icon) => {
                    let button = gtk::Button::from_icon_name(icon);
                    crate::header::set_icon_label(&button, action.header_label());
                    button.add_css_class("flat");
                    button
                }
            };
            button.set_action_name(Some(&detailed));
            button.set_visible(false);
            buttons.push((action, button));
        }
        menu.append_section(None, &section);
        let mut filed: Vec<gtk::Button> = Vec::new();
        for action in Action::FILING {
            let button = buttons.iter().find(|(known, _)| *known == action);
            if let Some((_, button)) = button.filter(|(_, button)| !filed.contains(button)) {
                filed.push(button.clone());
            }
        }
        let filing = crate::header_actions::linked(&filed.iter().collect::<Vec<_>>());
        filing.set_visible(false);
        let count = gtk::Label::new(None);
        count.add_css_class("selection-count");
        count.set_visible(false);
        let rotate = RotateButtons::default();
        rotate.widget.set_visible(false);
        Self {
            group,
            menu,
            actions,
            count,
            buttons,
            filing,
            rotate,
        }
    }

    /// The header's items: the count and its icon (clearing it), the
    /// buttons that rotate and crop, the other icons (the faces, the
    /// favourite's heart), then the actions with a label:
    /// first, linked, those that file or change the items, the Share and
    /// Add menus' among them.
    /// Each shows only while something is selected and one of its actions
    /// applies.
    pub fn header_items(&self) -> Vec<HeaderItem> {
        let icons = |of_selection: bool| {
            self.buttons
                .iter()
                .filter(move |(action, _)| {
                    matches!(action.in_header(), InHeader::Icon(_))
                        && action.on_selection() == of_selection
                })
                .map(|(_, button)| HeaderItem::Pinned(button.clone().upcast()))
        };
        let labelled = self
            .buttons
            .iter()
            .filter(|(action, _)| action.in_header() == InHeader::Label && !action.files())
            .map(|(_, button)| HeaderItem::Button(button.clone()));
        std::iter::once(HeaderItem::Pinned(self.count.clone().upcast()))
            .chain(icons(true))
            .chain(std::iter::once(HeaderItem::Pinned(
                self.rotate.widget.clone().upcast(),
            )))
            .chain(icons(false))
            .chain(std::iter::once(HeaderItem::Group(self.filing.clone())))
            .chain(labelled)
            .collect()
    }

    /// The header's button for `action`, to anchor what it opens.
    pub fn button(&self, action: Action) -> Option<gtk::Button> {
        self.buttons
            .iter()
            .find(|(known, _)| *known == action)
            .map(|(_, button)| button.clone())
    }

    /// Enables the actions that apply to `selected`, none without a
    /// timeline shown, and shows the count and actions in the header
    /// while something is selected.
    pub fn update(&self, selected: Option<&Selected>) {
        for (action, simple) in &self.actions {
            simple.set_enabled(selected.is_some_and(|selected| action.applies(selected)));
        }
        let count = selected.map_or(0, |selected| selected.count);
        self.count.set_label(&format!("{count} selected"));
        self.count.set_visible(count > 0);
        // The header stays as it is outside the two lists.
        let applies = |action: &Action| {
            count > 0
                && selected.is_some_and(|selected| {
                    action.applies(selected) && (*action != Action::Shrink || selected.heavy)
                })
        };
        for (_, button) in &self.buttons {
            let shown = self
                .buttons
                .iter()
                .any(|(action, other)| other == button && applies(action));
            button.set_visible(shown);
        }
        self.filing.set_visible(
            self.buttons
                .iter()
                .any(|(action, _)| action.files() && applies(action)),
        );
        // Photos and videos turn; one photo at a time crops.
        let editable =
            selected.filter(|selected| selected.count > 0 && !selected.trash && !selected.missing);
        self.rotate.widget.set_visible(editable.is_some());
        self.rotate.crop.set_sensitive(
            editable.is_some_and(|selected| selected.count == 1 && selected.photos == 1),
        );
    }

    /// Whether `action` applies to the selection.
    pub fn is_enabled(&self, action: Action) -> bool {
        self.actions
            .iter()
            .any(|(known, simple)| *known == action && simple.is_enabled())
    }

    /// Runs `action` if it applies: for shortcuts. Whether it ran.
    pub fn activate(&self, action: Action) -> bool {
        let Some((_, simple)) = self.actions.iter().find(|(known, _)| *known == action) else {
            return false;
        };
        if !simple.is_enabled() {
            return false;
        }
        simple.activate(None::<&glib::Variant>);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::demo::generate_items;

    fn selected(count: usize, single: Option<TimelineItem>, people: bool) -> Selected {
        let photos = match &single {
            Some(item) => usize::from(item.kind == MediaKind::Photo),
            None => count,
        };
        Selected {
            count,
            photos,
            total: 10,
            single,
            favourites: 0,
            hidden: 0,
            library: true,
            event: false,
            album: false,
            tag: false,
            trash: false,
            missing: false,
            heavy: false,
            heavy_elsewhere: false,
            originals_missing: 0,
            people,
        }
    }

    fn applying(selected: &Selected) -> Vec<Action> {
        Action::ALL
            .into_iter()
            .filter(|action| action.applies(selected))
            .collect()
    }

    #[test]
    fn each_action_applies_to_the_selection_it_suits() {
        use Action::*;
        let (export, copy, email, open_with, wallpaper) = (
            Share(crate::share::Share::Export),
            Share(crate::share::Share::Copy),
            Share(crate::share::Share::Email),
            Share(crate::share::Share::OpenWith),
            Share(crate::share::Share::Wallpaper),
        );
        let items = generate_items(200, 3);
        let photo = items
            .iter()
            .find(|item| item.kind == MediaKind::Photo)
            .cloned();
        let video = items
            .iter()
            .find(|item| item.kind != MediaKind::Photo)
            .cloned();
        assert_eq!(applying(&selected(0, None, true)), [Slideshow, SelectAll]);
        assert_eq!(
            applying(&selected(1, photo.clone(), true)),
            [
                Open,
                open_with,
                ShowInFolder,
                Faces,
                Slideshow,
                SelectAll,
                SelectNone,
                AddFavourite,
                AddToAlbum,
                AddTag,
                ChangeDate,
                SetPlace,
                ReplaceWith,
                RebuildThumbnails,
                copy,
                export,
                email,
                Print,
                wallpaper,
                Hide,
                MoveToTrash
            ]
        );
        // Faces needs People, and a photo.
        assert_eq!(
            applying(&selected(1, photo.clone(), false)),
            [
                Open,
                open_with,
                ShowInFolder,
                Slideshow,
                SelectAll,
                SelectNone,
                AddFavourite,
                AddToAlbum,
                AddTag,
                ChangeDate,
                SetPlace,
                ReplaceWith,
                RebuildThumbnails,
                copy,
                export,
                email,
                Print,
                wallpaper,
                Hide,
                MoveToTrash
            ]
        );
        assert_eq!(
            applying(&selected(1, video, true)),
            [
                Open,
                open_with,
                ShowInFolder,
                Slideshow,
                SelectAll,
                SelectNone,
                AddFavourite,
                AddToAlbum,
                AddTag,
                ChangeDate,
                SetPlace,
                RebuildThumbnails,
                copy,
                export,
                email,
                Hide,
                MoveToTrash
            ]
        );
        assert_eq!(
            applying(&selected(3, None, true)),
            [
                Slideshow,
                SelectAll,
                SelectNone,
                AddFavourite,
                AddToAlbum,
                AddTag,
                ChangeDate,
                SetPlace,
                RebuildThumbnails,
                copy,
                export,
                email,
                Print,
                Hide,
                MoveToTrash
            ]
        );
        assert_eq!(
            applying(&selected(10, None, true)),
            [
                Slideshow,
                SelectNone,
                AddFavourite,
                AddToAlbum,
                AddTag,
                ChangeDate,
                SetPlace,
                RebuildThumbnails,
                copy,
                export,
                email,
                Print,
                Hide,
                MoveToTrash
            ]
        );
        // In the Trash: open, restore or delete for good; never a
        // slideshow.
        assert_eq!(
            applying(&Selected {
                trash: true,
                ..selected(1, photo, true)
            }),
            [
                Open,
                ShowInFolder,
                SelectAll,
                SelectNone,
                Restore,
                DeleteForGood
            ]
        );
        assert_eq!(
            applying(&Selected {
                trash: true,
                ..selected(0, None, true)
            }),
            [SelectAll]
        );
    }

    #[test]
    fn a_picture_is_shown_in_the_library_from_elsewhere() {
        let items = generate_items(200, 3);
        let offered = |selected: Selected| applying(&selected).contains(&Action::ShowInLibrary);
        let elsewhere = |count, single| Selected {
            library: false,
            ..selected(count, single, false)
        };
        assert!(offered(elsewhere(1, Some(items[0].clone()))));
        // Photos shows it already; one picture at a time.
        assert!(!offered(selected(1, Some(items[0].clone()), false)));
        assert!(!offered(elsewhere(2, None)));
        // Photos shows neither the Trash's nor the hidden ones.
        assert!(!offered(Selected {
            trash: true,
            ..elsewhere(1, Some(items[0].clone()))
        }));
        assert!(!offered(Selected {
            hidden: 1,
            ..elsewhere(1, Some(items[0].clone()))
        }));
        assert!(matches!(Action::ShowInLibrary.in_header(), InHeader::No));
    }

    #[test]
    fn the_pictures_nearby_are_offered_for_one_located_picture() {
        let items = generate_items(200, 3);
        let offered = |selected: Selected| applying(&selected).contains(&Action::ShowNearby);
        let located = TimelineItem {
            located: true,
            ..items[0].clone()
        };
        assert!(offered(selected(1, Some(located.clone()), false)));
        // Without a position; several pictures.
        assert!(!offered(selected(1, Some(items[0].clone()), false)));
        assert!(!offered(selected(2, None, false)));
        // Its page shows neither the Trash nor the hidden ones.
        assert!(!offered(Selected {
            trash: true,
            ..selected(1, Some(located.clone()), false)
        }));
        assert!(!offered(selected(
            1,
            Some(TimelineItem {
                hidden: true,
                ..located
            }),
            false
        )));
        assert!(matches!(Action::ShowNearby.in_header(), InHeader::No));
    }

    #[test]
    fn printing_needs_a_photo_selected_with_its_original() {
        let offered = |selected: Selected| applying(&selected).contains(&Action::Print);
        // Nothing selected.
        assert!(!offered(selected(0, None, false)));
        // Only videos.
        assert!(!offered(Selected {
            photos: 0,
            ..selected(3, None, false)
        }));
        // Videos and a photo: the photo is printed.
        assert!(offered(Selected {
            photos: 1,
            ..selected(3, None, false)
        }));
        // Neither an original missing nor the Trash.
        assert!(!offered(Selected {
            originals_missing: 1,
            ..selected(3, None, false)
        }));
        assert!(!offered(Selected {
            trash: true,
            ..selected(3, None, false)
        }));
        // The menu only, with Ctrl+P.
        assert!(matches!(Action::Print.in_header(), InHeader::No));
        assert_eq!(Action::Print.label(), "Print…");
        assert_eq!(Action::Print.accel(), Some("<Control>p"));
    }

    #[test]
    fn thumbnails_are_rebuilt_while_an_original_is_there() {
        let offered = |originals_missing: usize| {
            applying(&Selected {
                originals_missing,
                ..selected(3, None, false)
            })
            .contains(&Action::RebuildThumbnails)
        };
        assert!(offered(0));
        assert!(offered(2));
        assert!(!offered(3));
    }

    #[test]
    fn hide_and_unhide_follow_the_hidden_items_selected() {
        let offered = |hidden: usize, trash: bool| {
            let actions = applying(&Selected {
                hidden,
                trash,
                ..selected(3, None, false)
            });
            (
                actions.contains(&Action::Hide),
                actions.contains(&Action::Unhide),
            )
        };
        assert_eq!(offered(0, false), (true, false));
        // A search finds both: either applies.
        assert_eq!(offered(1, false), (true, true));
        assert_eq!(offered(3, false), (false, true));
        assert_eq!(offered(3, true), (false, false));
    }

    #[test]
    fn only_one_picture_of_the_event_shown_becomes_its_cover() {
        let photo = generate_items(20, 3)
            .into_iter()
            .find(|item| item.kind == MediaKind::Photo);
        let offered = |count: usize, single: Option<TimelineItem>, event: bool, trash: bool| {
            applying(&Selected {
                event,
                trash,
                ..selected(count, single, false)
            })
            .contains(&Action::SetEventCover)
        };
        assert!(offered(1, photo.clone(), true, false));
        assert!(!offered(1, photo.clone(), false, false));
        assert!(!offered(2, None, true, false));
        assert!(!offered(1, photo, true, true));
        assert!(matches!(Action::SetEventCover.in_header(), InHeader::No));
    }

    #[test]
    fn some_of_the_events_pictures_move_to_a_new_event_from_the_menu() {
        let offered = |count: usize, event: bool, trash: bool| {
            applying(&Selected {
                total: 5,
                event,
                trash,
                ..selected(count, None, false)
            })
            .contains(&Action::MoveToNewEvent)
        };
        assert!(offered(1, true, false));
        assert!(offered(4, true, false));
        // All of them: nothing would stay.
        assert!(!offered(5, true, false));
        assert!(!offered(0, true, false));
        assert!(!offered(2, false, false));
        assert!(!offered(2, true, true));
        assert!(matches!(Action::MoveToNewEvent.in_header(), InHeader::No));
    }

    #[test]
    fn the_heart_adds_until_every_selected_item_is_a_favourite() {
        let favourites = |favourites: usize, album: bool| {
            applying(&Selected {
                favourites,
                album,
                ..selected(3, None, false)
            })
        };
        assert!(favourites(2, false).contains(&Action::AddFavourite));
        assert!(!favourites(2, false).contains(&Action::RemoveFavourite));
        assert!(favourites(3, false).contains(&Action::RemoveFavourite));
        assert!(!favourites(3, false).contains(&Action::AddFavourite));
        // Only an album's pictures can leave their album.
        assert!(!favourites(0, false).contains(&Action::RemoveFromAlbum));
        assert!(favourites(0, true).contains(&Action::RemoveFromAlbum));
        // Only a tag's pictures can lose it.
        let tagged = |tag: bool| {
            applying(&Selected {
                tag,
                ..selected(3, None, false)
            })
        };
        assert!(!tagged(false).contains(&Action::RemoveTag));
        assert!(tagged(true).contains(&Action::RemoveTag));
        // Nothing is shared while an original is missing.
        let copy = Action::Share(crate::share::Share::Copy);
        assert!(applying(&selected(3, None, false)).contains(&copy));
        assert!(
            !applying(&Selected {
                originals_missing: 1,
                ..selected(3, None, false)
            })
            .contains(&copy)
        );
        // Only Missing files' pictures can be removed from the library.
        assert!(!applying(&selected(3, None, false)).contains(&Action::RemoveFromLibrary));
        assert!(
            applying(&Selected {
                missing: true,
                ..selected(3, None, false)
            })
            .contains(&Action::RemoveFromLibrary)
        );
        // Only Heavy pictures' pictures can be shrunk, and only once
        // selected.
        assert!(!applying(&selected(3, None, false)).contains(&Action::Shrink));
        let heavy = |count| Selected {
            heavy: true,
            ..selected(count, None, false)
        };
        assert!(applying(&heavy(3)).contains(&Action::Shrink));
        assert!(!applying(&heavy(0)).contains(&Action::Shrink));
    }
}
