// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Sharing pictures with the rest of the desktop, without any service of
//! our own: no upload, no sync, no public link.
//!
//! - Dragging a selected picture out of a timeline, or the picture out of
//!   the viewer, and Copy (Ctrl+C) offer the originals as a list of files
//!   (`text/uri-list`): Files copies them, a browser or a mail client
//!   attaches them. Only a copy is offered, never a move, so a drop never
//!   takes a file out of the library.
//! - "Send by email…" opens a new message in the user's mail client with
//!   the originals attached, through the Email portal.
//! - "Open with…" asks which application to open the original with, every
//!   time, through GTK's [`gtk::FileLauncher`] (the OpenURI portal).
//! - "Set as wallpaper…" hands a photo to the Wallpaper portal, which
//!   shows a preview to confirm.
//!
//! What is shared is the original as it is on disk, its metadata and
//! location included, without the edits made in Shotwell: a drag must name
//! its files as it starts, before a copy could be rendered, and every way
//! of sharing hands the same files. "Export…" makes edited copies, without
//! the location by default. Items in the Trash, and those whose original
//! is missing, cannot be shared.
//!
//! The portals sit behind [`Desktop`], so tests hand a stand-in and never
//! reach a real one. Printing is #36.

use std::{cell::RefCell, path::PathBuf, rc::Rc};

use gtk::{gdk, gio, glib, prelude::*};

use crate::{
    header_actions,
    shortcuts::{self, Command},
    source::{LocalFuture, MediaKind, TimelineItem},
};

/// A way to share pictures.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Share {
    Copy,
    Email,
    OpenWith,
    Wallpaper,
}

impl Share {
    /// Every way, in the menus' order.
    pub const ALL: [Share; 4] = [Share::Copy, Share::Email, Share::OpenWith, Share::Wallpaper];

    pub fn name(self) -> &'static str {
        match self {
            Share::Copy => "copy",
            Share::Email => "email",
            Share::OpenWith => "open-with",
            Share::Wallpaper => "set-wallpaper",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Share::Copy => "Copy",
            Share::Email => "Send by email…",
            Share::OpenWith => "Open with…",
            Share::Wallpaper => "Set as wallpaper…",
        }
    }

    /// Whether it applies to `count` items, `single` the item while there
    /// is one, none of them in the Trash nor missing: copying and e-mail
    /// take any number, "Open with…" one item, "Set as wallpaper…" one
    /// photo.
    pub fn applies(self, count: usize, single: Option<&TimelineItem>) -> bool {
        match self {
            Share::Copy | Share::Email => count > 0,
            Share::OpenWith => single.is_some(),
            Share::Wallpaper => single.is_some_and(|item| item.kind == MediaKind::Photo),
        }
    }
}

/// What a drag or a copy offers for `files`: the files themselves, as a
/// file list, which GTK offers as `text/uri-list` (and to sandboxed
/// applications through the file transfer portal).
pub fn content(files: &[PathBuf]) -> gdk::ContentProvider {
    let files: Vec<gio::File> = files.iter().map(gio::File::for_path).collect();
    gdk::ContentProvider::for_value(&gdk::FileList::from_array(&files).to_value())
}

/// The longer edge of a drag's picture, in pixels.
const DRAG_ICON_EDGE: f32 = 96.0;

/// Shows `texture`, small, under the pointer while `drag` lasts; without
/// one, GTK's own icon.
pub fn drag_icon(drag: &gdk::Drag, texture: Option<gdk::Texture>) {
    let Some(texture) = texture else {
        return;
    };
    let (width, height) = (texture.width() as f32, texture.height() as f32);
    let scale = DRAG_ICON_EDGE / width.max(height).max(1.0);
    let picture = gtk::Picture::for_paintable(&texture);
    picture.set_size_request((width * scale) as i32, (height * scale) as i32);
    gtk::DragIcon::for_drag(drag).set_child(Some(&picture));
}

/// What sharing asks of the desktop. Each completes once the desktop has
/// taken the request, or with an error to show; a choice the user
/// dismissed is no error.
pub trait Desktop {
    /// Opens a new message in the user's mail client, `files` attached.
    fn email(
        &self,
        parent: Option<gtk::Window>,
        files: Vec<PathBuf>,
    ) -> LocalFuture<Result<(), String>>;

    /// Asks which application to open `file` with, then opens it there.
    fn open_with(
        &self,
        parent: Option<gtk::Window>,
        file: PathBuf,
    ) -> LocalFuture<Result<(), String>>;

    /// Offers `file` as the desktop's wallpaper, with a preview to
    /// confirm.
    fn set_wallpaper(
        &self,
        parent: Option<gtk::Window>,
        file: PathBuf,
    ) -> LocalFuture<Result<(), String>>;
}

/// The desktop's portals. The Email and Wallpaper portals are not given
/// the window: naming it to them takes the windowing system's own GDK
/// bindings, so their dialogs are not attached to it.
pub struct Portals;

const PORTAL_BUS: &str = "org.freedesktop.portal.Desktop";
const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";

/// Calls `method` of the portal `interface` with `files`, opened for
/// reading away from the main loop and passed as file descriptors;
/// `arguments` builds the call's arguments from their handles. The portal
/// goes on by itself: only a failed call is reported.
fn call_with_files(
    interface: &'static str,
    method: &'static str,
    files: Vec<PathBuf>,
    arguments: impl FnOnce(Vec<glib::variant::Handle>) -> glib::Variant + 'static,
) -> LocalFuture<Result<(), String>> {
    Box::pin(async move {
        let opened = gio::spawn_blocking(move || {
            files
                .iter()
                .map(std::fs::File::open)
                .collect::<Result<Vec<_>, _>>()
        })
        .await
        .map_err(|_| "The files could not be opened.".to_owned())?
        .map_err(|error| error.to_string())?;
        let descriptors = gio::UnixFDList::new();
        let mut handles = Vec::with_capacity(opened.len());
        for file in &opened {
            let index = descriptors
                .append(file)
                .map_err(|error| error.message().to_owned())?;
            handles.push(glib::variant::Handle(index));
        }
        let bus = gio::bus_get_future(gio::BusType::Session)
            .await
            .map_err(|error| error.message().to_owned())?;
        bus.call_with_unix_fd_list_future(
            Some(PORTAL_BUS),
            PORTAL_PATH,
            interface,
            method,
            Some(&arguments(handles)),
            None,
            gio::DBusCallFlags::NONE,
            -1,
            Some(&descriptors),
        )
        .await
        .map_err(|error| error.message().to_owned())?;
        Ok(())
    })
}

impl Desktop for Portals {
    fn email(
        &self,
        _parent: Option<gtk::Window>,
        files: Vec<PathBuf>,
    ) -> LocalFuture<Result<(), String>> {
        call_with_files(
            "org.freedesktop.portal.Email",
            "ComposeEmail",
            files,
            |handles| {
                let options = glib::VariantDict::new(None);
                options.insert_value("attachment_fds", &handles.to_variant());
                glib::Variant::tuple_from_iter(["".to_variant(), options.end()])
            },
        )
    }

    fn open_with(
        &self,
        parent: Option<gtk::Window>,
        file: PathBuf,
    ) -> LocalFuture<Result<(), String>> {
        let launcher = gtk::FileLauncher::new(Some(&gio::File::for_path(file)));
        launcher.set_always_ask(true);
        Box::pin(async move {
            match launcher.launch_future(parent.as_ref()).await {
                Ok(()) => Ok(()),
                Err(error)
                    if error.matches(gtk::DialogError::Dismissed)
                        || error.matches(gtk::DialogError::Cancelled)
                        || error.matches(gio::IOErrorEnum::Cancelled) =>
                {
                    Ok(())
                }
                Err(error) => Err(error.message().to_owned()),
            }
        })
    }

    fn set_wallpaper(
        &self,
        _parent: Option<gtk::Window>,
        file: PathBuf,
    ) -> LocalFuture<Result<(), String>> {
        call_with_files(
            "org.freedesktop.portal.Wallpaper",
            "SetWallpaperFile",
            vec![file],
            |handles| {
                let options = glib::VariantDict::new(None);
                options.insert_value("show-preview", &true.to_variant());
                options.insert_value("set-on", &"background".to_variant());
                glib::Variant::tuple_from_iter([
                    "".to_variant(),
                    handles[0].to_variant(),
                    options.end(),
                ])
            },
        )
    }
}

/// Called with the way to share chosen.
type ShareCallback = Box<dyn Fn(Share)>;

/// The action group of the viewer's Share menu.
pub const VIEWER_GROUP: &str = "viewer-share";

/// The label of the header's button that opens a Share menu.
pub const SHARE_LABEL: &str = "Share";

/// Opens `menu` under the header's `button`, or under "More actions"
/// while the button is folded into it; the menu goes once closed.
pub fn popup_menu(menu: &gio::MenuModel, button: &gtk::Button) -> gtk::PopoverMenu {
    let popover = gtk::PopoverMenu::from_model(Some(menu));
    popover.set_parent(&header_actions::anchor(button));
    popover.connect_closed(|popover| {
        let popover = popover.clone();
        glib::idle_add_local_once(move || popover.unparent());
    });
    popover.popup();
    popover
}

/// The viewer's Share menu: a header button listing the ways to share
/// that apply to the item shown; hidden while none does.
pub struct ShareMenu {
    pub button: gtk::Button,
    menu: gio::Menu,
    group: gio::SimpleActionGroup,
    actions: Vec<(Share, gio::SimpleAction)>,
    /// What its entries run, once connected.
    act: Rc<RefCell<Option<ShareCallback>>>,
}

impl Default for ShareMenu {
    fn default() -> Self {
        let act: Rc<RefCell<Option<ShareCallback>>> = Rc::default();
        let group = gio::SimpleActionGroup::new();
        let menu = gio::Menu::new();
        let mut actions = Vec::new();
        for share in Share::ALL {
            let action = gio::SimpleAction::new(share.name(), None);
            action.set_enabled(false);
            let act = Rc::clone(&act);
            action.connect_activate(move |_, _| {
                if let Some(act) = act.borrow().as_ref() {
                    act(share);
                }
            });
            group.add_action(&action);
            let item = gio::MenuItem::new(
                Some(share.label()),
                Some(&format!("{VIEWER_GROUP}.{}", share.name())),
            );
            item.set_attribute_value("hidden-when", Some(&"action-disabled".to_variant()));
            if share == Share::Copy
                && let Some(accel) = shortcuts::accel(Command::Copy)
            {
                item.set_attribute_value("accel", Some(&accel.to_variant()));
            }
            menu.append_item(&item);
            actions.push((share, action));
        }
        let button = gtk::Button::with_label(SHARE_LABEL);
        button.set_focus_on_click(false);
        button.set_visible(false);
        Self {
            button,
            menu,
            group,
            actions,
            act,
        }
    }
}

impl ShareMenu {
    /// Opens the menu under its button.
    pub fn popup(&self) -> gtk::PopoverMenu {
        let popover = popup_menu(self.menu.upcast_ref(), &self.button);
        popover.insert_action_group(VIEWER_GROUP, Some(&self.group));
        popover
    }

    /// `act` runs with the entry chosen.
    pub fn connect(&self, act: impl Fn(Share) + 'static) {
        self.act.replace(Some(Box::new(act)));
    }

    /// Enables what applies to `item`, if any, when `shareable` (out of
    /// the Trash, its original not missing).
    pub fn update(&self, item: Option<&TimelineItem>, shareable: bool) {
        let mut any = false;
        for (share, action) in &self.actions {
            let applies = shareable && item.is_some() && share.applies(1, item);
            action.set_enabled(applies);
            any |= applies;
        }
        self.button.set_visible(any);
    }

    /// Whether `share` applies to the item shown.
    pub fn applies(&self, share: Share) -> bool {
        self.actions
            .iter()
            .any(|(known, action)| *known == share && action.is_enabled())
    }

    /// Runs `share` if it applies: for shortcuts. Whether it ran.
    pub fn activate(&self, share: Share) -> bool {
        if !self.applies(share) {
            return false;
        }
        if let Some(act) = self.act.borrow().as_ref() {
            act(share);
        }
        true
    }
}
