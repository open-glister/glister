// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Sharing pictures with the rest of the desktop, without any service of
//! our own: no upload, no sync, no public link.
//!
//! - "Export to a folder…" opens "Export…" ([`crate::export_dialog`]):
//!   JPEG copies in a folder.
//! - "Send by email…" opens a new message in the user's mail client with
//!   the pictures attached, through the Email portal.
//! - "Open with…" asks which application to open the picture with, every
//!   time, through GTK's [`gtk::FileLauncher`] (the OpenURI portal).
//! - Dragging a selected picture out of a timeline, or the picture out of
//!   the viewer, and "Copy" (Ctrl+C) offer the pictures as a list of
//!   files (`text/uri-list`): Files copies them, a browser or a mail
//!   client attaches them. Only a copy is offered, never a move, so a drop
//!   never takes a file out of the library.
//! - "Set as wallpaper…" hands a photo to the Wallpaper portal, which
//!   shows a preview to confirm; it stays on this computer.
//!
//! Every way hands the pictures as they are shown. A picture shown as its
//! file says leaves as its original. A photo shown otherwise (edited in
//! Shotwell, rotated in Glister) leaves as a copy made as "Export…" makes
//! it ([`COPY_QUALITY`], full size, the edits rendered, its metadata
//! kept), in a folder of its own under [`copies_root`]. A drag and a copy
//! must offer their files as they start, before a copy could be made: they
//! offer a list whose copies are made when another application first
//! reads it ([`content_later`]).
//!
//! The "Remove location" setting, on until turned off in Settings,
//! applies to exports, e-mail and "Open with…": these then get such a
//! copy of every photo, without GPS position nor place name. Glister
//! cannot take the location alone out of a file, so the copies are
//! re-encoded; built from the library's values, as Export's are, they
//! carry nothing else of the original's metadata (maker notes, previews,
//! a Motion Photo's clip). A video's copy holds its picture and sound as
//! they are, without its location. A drag, Ctrl+C and the wallpaper keep
//! the location. Items in the Trash, and those whose original is missing,
//! cannot be shared.
//!
//! The application that receives copies reads them when it likes: a mail
//! client may attach them only once the message is sent. So they stay
//! [`COPIES_KEPT`], and older ones are removed as the window opens and
//! before each new set of copies; those the desktop refused go at once.
//!
//! The portals sit behind [`Desktop`], so tests hand a stand-in and never
//! reach a real one. Printing is #36.

use std::{
    cell::RefCell,
    fs, io,
    os::unix::fs::{DirBuilderExt, MetadataExt},
    path::{Path, PathBuf},
    rc::Rc,
    time::{Duration, SystemTime},
};

use gtk::{gdk, gio, glib, prelude::*, subclass::prelude::ObjectSubclassIsExt};

use crate::{
    header_actions,
    shortcuts::{self, Command},
    source::{LocalFuture, MediaKind, TimelineItem},
};

/// A way to share pictures.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Share {
    Export,
    Copy,
    Email,
    OpenWith,
    Wallpaper,
}

impl Share {
    /// Every way, in the menus' order: those that send pictures away
    /// first.
    pub const ALL: [Share; 5] = [
        Share::Export,
        Share::Email,
        Share::Copy,
        Share::OpenWith,
        Share::Wallpaper,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Share::Export => "export",
            Share::Copy => "copy",
            Share::Email => "email",
            Share::OpenWith => "open-with",
            Share::Wallpaper => "set-wallpaper",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Share::Export => "Export to a folder…",
            Share::Copy => "Copy",
            Share::Email => "Send by email…",
            Share::OpenWith => "Open with…",
            Share::Wallpaper => "Set as wallpaper…",
        }
    }

    /// Whether "Remove location" makes it hand copies made without the
    /// location: whether it hands files to another application, which may
    /// send them on. Copying hands the originals, as a drag does; the
    /// wallpaper stays on this computer; exporting makes copies of its own.
    pub fn may_remove_location(self) -> bool {
        matches!(self, Share::Email | Share::OpenWith)
    }

    /// Whether the Share menus, the header's and the viewer's, offer it:
    /// what sends pictures out. Copying and opening with another
    /// application are the picture's menu's, and Ctrl+C's.
    pub fn in_share_menu(self) -> bool {
        matches!(self, Share::Export | Share::Email | Share::Wallpaper)
    }

    /// The menus' section: the ways to send pictures away, then those to
    /// open them elsewhere on this computer.
    pub fn section(self) -> u8 {
        match self {
            Share::Export | Share::Email | Share::Copy => 0,
            Share::OpenWith | Share::Wallpaper => 1,
        }
    }

    /// The window's shortcut for it, which the menus show.
    pub fn accel(self) -> Option<&'static str> {
        match self {
            Share::Export => shortcuts::accel(Command::Export),
            Share::Copy => shortcuts::accel(Command::Copy),
            Share::Email | Share::OpenWith | Share::Wallpaper => None,
        }
    }

    /// Whether it applies to `count` items, `single` the item while there
    /// is one, none of them in the Trash nor missing: copying and e-mail
    /// take any number, "Open with…" one item, "Set as wallpaper…" one
    /// photo.
    pub fn applies(self, count: usize, single: Option<&TimelineItem>) -> bool {
        match self {
            Share::Export | Share::Copy | Share::Email => count > 0,
            Share::OpenWith => single.is_some(),
            Share::Wallpaper => single.is_some_and(|item| item.kind == MediaKind::Photo),
        }
    }
}

/// What a drag or a copy offers for `files`: the files themselves, as a
/// file list, which GTK offers as `text/uri-list` (and to sandboxed
/// applications through the file transfer portal).
pub fn content(files: &[PathBuf]) -> gdk::ContentProvider {
    gdk::ContentProvider::for_value(&file_list(files).to_value())
}

/// `files` as a file list; there must be one at least.
fn file_list(files: &[PathBuf]) -> gdk::FileList {
    let files: Vec<gio::File> = files.iter().map(gio::File::for_path).collect();
    gdk::FileList::from_array(&files)
}

/// Makes the copies a drag or a copy offers, once read: their files, in
/// order, or why none was made.
pub type MakeCopies = Box<dyn FnOnce() -> LocalFuture<Result<Vec<PathBuf>, String>>>;

/// What a drag or a copy offers for `originals` and the copies `make`
/// makes: the same file list as [`content`], with the originals first,
/// whose copies are made only when another application first reads it,
/// then handed to every reader. A drag must offer its content as it
/// starts, before a copy could be made.
pub fn content_later(originals: Vec<PathBuf>, make: MakeCopies) -> gdk::ContentProvider {
    let later: FilesLater = glib::Object::new();
    later.imp().originals.replace(originals);
    later
        .imp()
        .copies
        .replace(Some(later::Copies::Wanted(make)));
    later.upcast()
}

glib::wrapper! {
    /// The content of [`content_later`].
    pub struct FilesLater(ObjectSubclass<later::FilesLater>) @extends gdk::ContentProvider;
}

impl FilesLater {
    /// The file list, once the copies are made: at once when they are,
    /// else when they will be. The copies are made the first time.
    fn files(&self) -> async_channel::Receiver<Result<gdk::FileList, String>> {
        let (sender, receiver) = async_channel::bounded(1);
        let mut copies = self.imp().copies.borrow_mut();
        match copies.take() {
            Some(later::Copies::Made(made)) => {
                let _ = sender.try_send(made.clone());
                *copies = Some(later::Copies::Made(made));
            }
            Some(later::Copies::Making(mut waiting)) => {
                waiting.push(sender);
                *copies = Some(later::Copies::Making(waiting));
            }
            Some(later::Copies::Wanted(make)) => {
                *copies = Some(later::Copies::Making(vec![sender]));
                let making = make();
                let weak = self.downgrade();
                glib::spawn_future_local(async move {
                    let made = making.await;
                    let Some(later) = weak.upgrade() else {
                        return;
                    };
                    let made = made.and_then(|copies| {
                        let mut files = later.imp().originals.borrow().clone();
                        files.extend(copies);
                        if files.is_empty() {
                            return Err("No copy was made.".to_owned());
                        }
                        Ok(file_list(&files))
                    });
                    let waiting = later
                        .imp()
                        .copies
                        .replace(Some(later::Copies::Made(made.clone())));
                    if let Some(later::Copies::Making(waiting)) = waiting {
                        for sender in waiting {
                            let _ = sender.try_send(made.clone());
                        }
                    }
                });
            }
            None => {
                let _ = sender.try_send(Err("Nothing to offer.".to_owned()));
            }
        }
        receiver
    }
}

mod later {
    use std::{cell::RefCell, future::Future, path::PathBuf, pin::Pin};

    use gtk::{gdk, gio, glib, prelude::*, subclass::prelude::*};

    use super::MakeCopies;

    /// Where the copies of a [`super::FilesLater`] are.
    pub(super) enum Copies {
        /// Not read yet: how to make them.
        Wanted(MakeCopies),
        /// Being made, for these readers.
        Making(Vec<async_channel::Sender<Result<gdk::FileList, String>>>),
        /// Made, as a file list with the originals; or why not.
        Made(Result<gdk::FileList, String>),
    }

    #[derive(Default)]
    pub struct FilesLater {
        pub(super) originals: RefCell<Vec<PathBuf>>,
        pub(super) copies: RefCell<Option<Copies>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for FilesLater {
        const NAME: &'static str = "GlisterFilesLater";
        type Type = super::FilesLater;
        type ParentType = gdk::ContentProvider;
    }

    impl ObjectImpl for FilesLater {}

    impl gdk::subclass::prelude::ContentProviderImpl for FilesLater {
        /// The types a file list is written as (`text/uri-list`, the file
        /// transfer portal's), not the list itself: read in this process,
        /// it would be wanted at once, before the copies are made.
        fn formats(&self) -> gdk::ContentFormats {
            let list = gdk::ContentFormats::for_type(gdk::FileList::static_type())
                .union_serialize_mime_types();
            list.mime_types()
                .iter()
                .fold(gdk::ContentFormatsBuilder::new(), |formats, mime_type| {
                    formats.add_mime_type(mime_type)
                })
                .build()
        }

        fn write_mime_type_future(
            &self,
            mime_type: &str,
            stream: &gio::OutputStream,
            io_priority: glib::Priority,
        ) -> Pin<Box<dyn Future<Output = Result<(), glib::Error>> + 'static>> {
            let files = self.obj().files();
            let mime_type = mime_type.to_owned();
            let stream = stream.clone();
            Box::pin(async move {
                let files = files
                    .recv()
                    .await
                    .unwrap_or_else(|_| Err("The window is closed.".to_owned()))
                    .map_err(|error| glib::Error::new(gio::IOErrorEnum::Failed, &error))?;
                gdk::content_serialize_future(&stream, &mime_type, &files.to_value(), io_priority)
                    .await
            })
        }

        /// The file list, once the copies are made. Otherwise "not
        /// supported", on which GTK reads it, in this process too, through
        /// [`Self::write_mime_type_future`], which waits for them.
        fn value(&self, type_: glib::Type) -> Result<glib::Value, glib::Error> {
            match &*self.copies.borrow() {
                Some(Copies::Made(Ok(files))) if type_ == gdk::FileList::static_type() => {
                    Ok(files.to_value())
                }
                _ => Err(glib::Error::new(
                    gio::IOErrorEnum::NotSupported,
                    "The copies are not made yet, or not wanted as this type.",
                )),
            }
        }
    }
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

/// What sharing, and replacing a photo's file, ask of the desktop. Each
/// completes once the desktop has taken the request, or with an error to
/// show; a choice the user dismissed is no error.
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

    /// Opens the folder holding `file` in the file manager, `file`
    /// selected.
    fn show_in_folder(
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

    /// Asks for a picture file, to replace a photo's file with. Completes
    /// with the file chosen, or `None` if the user chose none.
    fn choose_picture(
        &self,
        parent: Option<gtk::Window>,
    ) -> LocalFuture<Result<Option<PathBuf>, String>>;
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

    fn show_in_folder(
        &self,
        parent: Option<gtk::Window>,
        file: PathBuf,
    ) -> LocalFuture<Result<(), String>> {
        // The OpenURI portal, or the file manager's `ShowItems` without it.
        let launcher = gtk::FileLauncher::new(Some(&gio::File::for_path(file)));
        Box::pin(async move {
            match launcher
                .open_containing_folder_future(parent.as_ref())
                .await
            {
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

    fn choose_picture(
        &self,
        parent: Option<gtk::Window>,
    ) -> LocalFuture<Result<Option<PathBuf>, String>> {
        let filter = gtk::FileFilter::new();
        filter.set_name(Some("Pictures"));
        filter.add_mime_type("image/*");
        let filters = gio::ListStore::new::<gtk::FileFilter>();
        filters.append(&filter);
        let chooser = gtk::FileDialog::builder()
            .title("Replace With")
            .accept_label("Replace")
            .modal(true)
            .filters(&filters)
            .build();
        Box::pin(async move {
            match chooser.open_future(parent.as_ref()).await {
                Ok(file) => Ok(file.path()),
                Err(error)
                    if error.matches(gtk::DialogError::Dismissed)
                        || error.matches(gtk::DialogError::Cancelled) =>
                {
                    Ok(None)
                }
                Err(error) => Err(error.message().to_owned()),
            }
        })
    }
}

/// The JPEG quality of the copies made without location: at full size,
/// hard to tell from the original.
pub const COPY_QUALITY: u8 = 95;

/// How long copies made without location stay for the application that
/// received them.
pub const COPIES_KEPT: Duration = Duration::from_hours(24);

/// Where copies made without location wait for the application that
/// received them: a folder per set, private to the user, in the user's
/// cache.
pub fn copies_root() -> PathBuf {
    glib::user_cache_dir().join("glister").join("shared")
}

/// The time before which copies made without location are removed:
/// [`COPIES_KEPT`] ago.
pub fn oldest_kept() -> SystemTime {
    SystemTime::now()
        .checked_sub(COPIES_KEPT)
        .unwrap_or(SystemTime::UNIX_EPOCH)
}

/// Where pictures shared go: the desktop, and the folder copies made
/// without location wait in.
pub struct Sharing {
    pub desktop: Rc<dyn Desktop>,
    /// [`copies_root`], or a test's own folder.
    pub copies: PathBuf,
}

impl Sharing {
    /// The desktop's portals, the copies in the user's cache.
    pub fn portals() -> Self {
        Self {
            desktop: Rc::new(Portals),
            copies: copies_root(),
        }
    }
}

/// The start of the name of a set of copies, before a random UUID.
const SET_PREFIX: &str = "copies-";

/// Whether `name` is one [`new_copies_folder`] gives: [`SET_PREFIX`] and
/// a UUID.
fn is_set_name(name: &str) -> bool {
    name.strip_prefix(SET_PREFIX).is_some_and(|uuid| {
        uuid.len() == 36
            && uuid.char_indices().all(|(index, c)| match index {
                8 | 13 | 18 | 23 => c == '-',
                _ => c.is_ascii_hexdigit(),
            })
    })
}

/// Whether `metadata`, read without following a link, is a folder of the
/// user's own: never a link to one.
fn own_folder(metadata: &fs::Metadata) -> bool {
    metadata.file_type().is_dir()
        && gio::Credentials::new()
            .unix_user()
            .is_ok_and(|user| user == metadata.uid())
}

/// Removes the sets of copies under `root` last changed before `cutoff`,
/// then makes a new, empty folder for the next set and returns it. Blocks
/// on the disk: for a worker thread.
pub fn new_copies_folder(root: &Path, cutoff: SystemTime) -> io::Result<PathBuf> {
    remove_copies_before(root, cutoff);
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(root)?;
    let folder = root.join(format!("{SET_PREFIX}{}", glib::uuid_string_random()));
    fs::DirBuilder::new().mode(0o700).create(&folder)?;
    Ok(folder)
}

/// Removes the sets of copies under `root` last changed before `cutoff`;
/// one that cannot be removed waits for the next time. Only a real folder
/// of the user's is looked into, and only its folders named as sets are
/// removed: a link, there or in place of `root`, is never followed. Blocks
/// on the disk.
pub fn remove_copies_before(root: &Path, cutoff: SystemTime) {
    if !fs::symlink_metadata(root).is_ok_and(|metadata| own_folder(&metadata)) {
        return;
    }
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let set = entry.file_name().to_str().is_some_and(is_set_name);
        let old = fs::symlink_metadata(&path).is_ok_and(|metadata| {
            own_folder(&metadata) && metadata.modified().is_ok_and(|modified| modified < cutoff)
        });
        if set && old {
            remove_set(&path);
        }
    }
}

/// Removes the set of copies `folder`: its files, and any link in it
/// itself, never what it points to, then the folder. A folder within it,
/// which Glister never makes, keeps it there. Blocks on the disk.
pub fn remove_set(folder: &Path) {
    let Ok(entries) = fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten() {
        // The entry's own type: a link is not followed.
        if entry
            .file_type()
            .is_ok_and(|kind| kind.is_file() || kind.is_symlink())
        {
            let _ = fs::remove_file(entry.path());
        }
    }
    let _ = fs::remove_dir(folder);
}

/// Called with the way to share chosen.
type ShareCallback = Box<dyn Fn(Share)>;

/// The action group of the viewer's Share menu.
pub const VIEWER_GROUP: &str = "viewer-share";

/// The label of the header's button that opens a Share menu.
pub const SHARE_LABEL: &str = "Share";

/// The icon before it.
pub const SHARE_ICON: &str = "send-to-symbolic";

/// The header's button that opens a Share menu.
pub fn share_button() -> gtk::Button {
    header_actions::menu_button(Some(SHARE_ICON), SHARE_LABEL)
}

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
        let sections = [gio::Menu::new(), gio::Menu::new()];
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
            if let Some(accel) = share.accel() {
                item.set_attribute_value("accel", Some(&accel.to_variant()));
            }
            if share.in_share_menu() {
                sections[usize::from(share.section())].append_item(&item);
            }
            actions.push((share, action));
        }
        for section in &sections {
            menu.append_section(None, section);
        }
        let button = share_button();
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
            any |= applies && share.in_share_menu();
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

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    #[test]
    fn each_set_of_copies_gets_a_private_folder_until_it_is_old() {
        let dir = tempfile::tempdir().expect("temporary folder");
        let root = dir.path().join("shared");
        let first = new_copies_folder(&root, SystemTime::UNIX_EPOCH).expect("a folder");
        fs::write(first.join("IMG_1.jpg"), b"copy").expect("a copy");
        let second = new_copies_folder(&root, SystemTime::UNIX_EPOCH).expect("another");
        assert_ne!(first, second);
        for folder in [&root, &first, &second] {
            let mode = fs::metadata(folder).expect("metadata").permissions().mode();
            assert_eq!(mode & 0o777, 0o700, "{}", folder.display());
        }
        // A file beside them is not a set of copies.
        fs::write(root.join("note"), b"keep").expect("a file");

        // Newer than the cutoff, they stay.
        remove_copies_before(&root, SystemTime::now() - Duration::from_mins(1));
        assert!(first.join("IMG_1.jpg").is_file() && second.is_dir());
        // Older, they go, as the next set is made.
        let third =
            new_copies_folder(&root, SystemTime::now() + Duration::from_mins(1)).expect("third");
        assert!(!first.exists() && !second.exists());
        assert!(third.is_dir() && root.join("note").is_file());
        // A root not made yet is no error.
        remove_copies_before(&dir.path().join("none"), SystemTime::now());
    }

    #[test]
    fn removing_old_copies_follows_no_link_and_spares_other_folders() {
        let later = SystemTime::now() + Duration::from_mins(1);
        let dir = tempfile::tempdir().expect("temporary folder");
        // Somewhere a link might point to: a folder named as a set.
        let elsewhere = dir.path().join("elsewhere");
        let precious = elsewhere.join(format!("{SET_PREFIX}{}", glib::uuid_string_random()));
        fs::create_dir_all(&precious).expect("a folder");
        fs::write(precious.join("photo.jpg"), b"keep").expect("a file");

        // The root itself a link: left alone, and what it points to.
        let linked_root = dir.path().join("linked");
        std::os::unix::fs::symlink(&elsewhere, &linked_root).expect("a link");
        remove_copies_before(&linked_root, later);
        assert!(precious.join("photo.jpg").is_file());
        assert!(linked_root.is_symlink());

        // In a real root: a link named as a set, and a folder of another
        // name, stay; a set holding a link loses the link, not its target.
        let root = dir.path().join("shared");
        let set = new_copies_folder(&root, SystemTime::UNIX_EPOCH).expect("a set");
        fs::write(set.join("IMG_1.jpg"), b"copy").expect("a copy");
        std::os::unix::fs::symlink(precious.join("photo.jpg"), set.join("link.jpg"))
            .expect("a link");
        let linked_set = root.join(format!("{SET_PREFIX}{}", glib::uuid_string_random()));
        std::os::unix::fs::symlink(&precious, &linked_set).expect("a link");
        let foreign = root.join("copies-mine");
        fs::create_dir(&foreign).expect("a folder");
        fs::write(foreign.join("photo.jpg"), b"keep").expect("a file");

        remove_copies_before(&root, later);
        assert!(!set.exists(), "the set goes");
        assert!(linked_set.is_symlink() && precious.join("photo.jpg").is_file());
        assert!(foreign.join("photo.jpg").is_file());
        assert!(is_set_name(
            &set.file_name().expect("a name").to_string_lossy()
        ));
        assert!(!is_set_name("copies-mine"));
    }
}
