// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Sharing: a drag from a selected picture offers the selection's
//! originals and leaves the selection as it was; Ctrl+C copies them, from
//! the timeline or the viewer; "Send by email…", "Open with…" and "Set as
//! wallpaper…" ask the desktop, here a stand-in that only records, the
//! first two with copies without location while "Remove location" is on
//! in Settings; every way hands an edited photo as a copy, as shown; and
//! nothing in the Trash or whose original is missing is shared.

use std::{
    cell::{Cell, RefCell},
    path::{Path, PathBuf},
    rc::Rc,
    time::Duration,
};

use gtk::{gdk, gio, glib, prelude::*};

use super::{
    CTRL, NONE, SmallLibrary, choose_in_sidebar, click, controller, descendants, generate_items,
    header_button, label_shown, menu_entry, open_first_photo, photos, press_shortcut, run_for,
    selected, shown_timeline, switch_setting, test_application, tile_centre, viewer_widget,
};
use crate::{
    share::{COPY_QUALITY, Desktop, Sharing},
    source::{ExportMetadata, LocalFuture, MediaKind, TimelineItem},
    timeline_view::TimelineView,
};

/// A desktop that records what it is asked, and does nothing.
#[derive(Default)]
pub(super) struct RecordingDesktop {
    /// Each request, by name, with its files.
    asked: RefCell<Vec<(&'static str, Vec<PathBuf>)>>,
    /// Whether it refuses each request.
    refuse: Cell<bool>,
    /// The picture the next file chooser chooses.
    pub(super) chosen: RefCell<Option<PathBuf>>,
}

impl RecordingDesktop {
    fn record(&self, what: &'static str, files: Vec<PathBuf>) -> LocalFuture<Result<(), String>> {
        self.asked.borrow_mut().push((what, files));
        let answer = if self.refuse.get() {
            Err("refused".to_owned())
        } else {
            Ok(())
        };
        Box::pin(std::future::ready(answer))
    }
}

impl Desktop for RecordingDesktop {
    fn email(
        &self,
        _parent: Option<gtk::Window>,
        files: Vec<PathBuf>,
    ) -> LocalFuture<Result<(), String>> {
        self.record("email", files)
    }

    fn open_with(
        &self,
        _parent: Option<gtk::Window>,
        file: PathBuf,
    ) -> LocalFuture<Result<(), String>> {
        self.record("open with", vec![file])
    }

    fn show_in_folder(
        &self,
        _parent: Option<gtk::Window>,
        file: PathBuf,
    ) -> LocalFuture<Result<(), String>> {
        self.record("show in folder", vec![file])
    }

    fn set_wallpaper(
        &self,
        _parent: Option<gtk::Window>,
        file: PathBuf,
    ) -> LocalFuture<Result<(), String>> {
        self.record("wallpaper", vec![file])
    }

    /// The file set in `chosen`, taken: the next one asked for is none.
    fn choose_picture(
        &self,
        _parent: Option<gtk::Window>,
    ) -> LocalFuture<Result<Option<PathBuf>, String>> {
        Box::pin(std::future::ready(Ok(self.chosen.take())))
    }
}

/// Sharing with a recording desktop, the copies in `library`'s own
/// temporary folder.
pub(super) fn recording(library: &SmallLibrary) -> (Sharing, Rc<RecordingDesktop>) {
    let desktop = Rc::new(RecordingDesktop::default());
    let sharing = Sharing {
        desktop: Rc::clone(&desktop) as _,
        copies: library.scratch.path().join("shared"),
    };
    (sharing, desktop)
}

/// The main window over `library`, sharing with a recording desktop.
pub(super) fn share_window(
    library: Rc<SmallLibrary>,
) -> (gtk::ApplicationWindow, gtk::Widget, Rc<RecordingDesktop>) {
    crate::style::install();
    let (sharing, desktop) = recording(&library);
    let window = crate::main_window::build_with(
        &test_application(),
        library,
        None,
        None,
        None,
        Rc::new(crate::video_player::preview),
        sharing,
    );
    window.set_default_size(1000, 700);
    window.present();
    run_for(Duration::from_millis(200));
    let root = window.clone().upcast::<gtk::Widget>();
    (window, root, desktop)
}

/// Where [`SmallLibrary`] keeps the original of `item`.
fn original(item: &TimelineItem) -> PathBuf {
    PathBuf::from(format!("/home/user/Pictures/{}.jpg", item.id.0))
}

fn uri(item: &TimelineItem) -> String {
    gio::File::for_path(original(item)).uri().to_string()
}

/// The URIs of the files `content` offers, if it offers files; and that
/// it offers them as `text/uri-list`.
fn uris(content: &gdk::ContentProvider) -> Vec<String> {
    assert!(
        content
            .formats()
            .union_serialize_mime_types()
            .contain_mime_type("text/uri-list")
    );
    content
        .value(gdk::FileList::static_type())
        .expect("a file list")
        .get::<gdk::FileList>()
        .expect("a file list")
        .files()
        .iter()
        .map(|file| file.uri().to_string())
        .collect()
}

/// The URIs `content` writes as `text/uri-list` for another application,
/// once it has.
fn read_uris(content: &gdk::ContentProvider) -> Vec<String> {
    let stream = gio::MemoryOutputStream::new_resizable();
    let written = Rc::new(RefCell::new(None));
    glib::spawn_future_local({
        let (content, stream, written) = (content.clone(), stream.clone(), Rc::clone(&written));
        async move {
            let result = content
                .write_mime_type_future("text/uri-list", &stream, glib::Priority::DEFAULT)
                .await;
            written.replace(Some(result));
        }
    });
    run_for(Duration::from_millis(200));
    written
        .take()
        .expect("written by now")
        .expect("a file list");
    stream.close(gio::Cancellable::NONE).expect("closed");
    String::from_utf8(stream.steal_as_bytes().to_vec())
        .expect("text")
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(str::to_owned)
        .collect()
}

/// The file at `uri`.
fn path_of(uri: &str) -> PathBuf {
    gio::File::for_uri(uri).path().expect("a local file")
}

/// The URIs the clipboard holds, if files.
fn clipboard_uris(window: &gtk::ApplicationWindow) -> Option<Vec<String>> {
    window.clipboard().content().map(|content| uris(&content))
}

/// A press of the primary button on the item at `index` of `view`,
/// through the view's gesture.
fn press(view: &TimelineView, index: usize) -> gtk::GestureClick {
    let gesture = controller::<gtk::GestureClick>(view, |gesture| gesture.button() == 1);
    let (x, y) = tile_centre(view, index);
    gesture.emit_by_name::<()>("pressed", &[&1i32, &f64::from(x), &f64::from(y)]);
    run_for(Duration::from_millis(20));
    gesture
}

/// What the view's drag source offers as a drag starts at the item at
/// `index`.
fn drag_from(view: &TimelineView, index: usize) -> Option<gdk::ContentProvider> {
    let source = controller::<gtk::DragSource>(view, |_| true);
    let (x, y) = tile_centre(view, index);
    source.emit_by_name::<Option<gdk::ContentProvider>>("prepare", &[&f64::from(x), &f64::from(y)])
}

/// The window's header's Share button, if offered.
fn share_button(root: &gtk::Widget) -> Option<gtk::Button> {
    header_button(root, "Share")
}

/// The viewer's Share button, if offered.
fn viewer_share(root: &gtk::Widget) -> Option<gtk::Button> {
    descendants::<gtk::Button>(&viewer_widget(root))
        .into_iter()
        .find(|button| {
            button.is_visible()
                && descendants::<gtk::Label>(button.upcast_ref())
                    .iter()
                    .any(|label| label.label() == "Share")
        })
}

#[gtk::test]
fn a_drag_from_a_selected_picture_offers_the_selection_and_keeps_it() {
    let items = generate_items(20, 7);
    let (window, root, _) = share_window(Rc::new(SmallLibrary::new(items)));
    let view = shown_timeline(&root);
    let items = view.items();
    click(&view, 1, NONE);
    click(&view, 3, CTRL);

    // Pressed, a selected picture keeps the selection: a drag may follow.
    let gesture = press(&view, 3);
    assert_eq!(selected(&view), [1, 3]);
    let content = drag_from(&view, 3).expect("a drag of the selection");
    assert_eq!(uris(&content), [uri(&items[1]), uri(&items[3])]);
    // The drag cancels the click: no release narrows the selection.
    gesture.emit_by_name::<()>("cancel", &[&None::<gdk::EventSequence>]);
    release(&view, &gesture, 3);
    assert_eq!(selected(&view), [1, 3]);

    // Moved as far as a drag would, but with none, neither.
    let gesture = press(&view, 3);
    release(&view, &gesture, 5);
    assert_eq!(selected(&view), [1, 3]);

    // Released without a drag, it is a click: only it stays selected.
    let gesture = press(&view, 3);
    release(&view, &gesture, 3);
    assert_eq!(selected(&view), [3]);

    // From a picture not selected, which the press selects, a drag draws
    // a band instead.
    press(&view, 5);
    assert_eq!(selected(&view), [5]);
    assert!(drag_from(&view, 5).is_none());
    window.close();
    run_for(Duration::from_millis(50));
}

/// Releases the press of `gesture` on the item at `index` of `view`.
fn release(view: &TimelineView, gesture: &gtk::GestureClick, index: usize) {
    let (x, y) = tile_centre(view, index);
    gesture.emit_by_name::<()>("released", &[&1i32, &f64::from(x), &f64::from(y)]);
    run_for(Duration::from_millis(20));
}

/// Holds the press of `gesture` past the double-click time, when GTK
/// stops waiting for a second press while the button is still down.
fn hold(view: &TimelineView, gesture: &gtk::GestureClick) {
    let double_click = view.settings().gtk_double_click_time();
    run_for(Duration::from_millis(
        u64::try_from(double_click).unwrap_or(400) + 50,
    ));
    gesture.emit_by_name::<()>("stopped", &[]);
}

#[gtk::test]
fn a_slow_click_on_a_selected_picture_still_narrows_the_selection() {
    let items = generate_items(20, 7);
    let (window, root, _) = share_window(Rc::new(SmallLibrary::new(items)));
    let view = shown_timeline(&root);
    click(&view, 1, NONE);
    click(&view, 2, CTRL);
    click(&view, 3, CTRL);

    // Held past the double-click time, a click on one of three selected
    // pictures still selects it alone.
    let gesture = press(&view, 1);
    hold(&view, &gesture);
    release(&view, &gesture, 1);
    assert_eq!(selected(&view), [1]);

    // And on the only one selected, it still deselects it.
    let gesture = press(&view, 1);
    hold(&view, &gesture);
    release(&view, &gesture, 1);
    assert!(selected(&view).is_empty());
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn ctrl_c_copies_the_selected_files_or_the_one_viewed() {
    let items = generate_items(20, 7);
    let (window, root, _) = share_window(Rc::new(SmallLibrary::new(items)));
    let view = shown_timeline(&root);
    let items = view.items();
    click(&view, 2, NONE);
    click(&view, 4, CTRL);
    assert!(press_shortcut(&window, "<Control>c"));
    assert_eq!(
        clipboard_uris(&window),
        Some(vec![uri(&items[2]), uri(&items[4])])
    );

    // In the viewer, the picture shown, which a drag also offers.
    open_first_photo(&root);
    let first = &items[photos(&view)[0] as usize];
    assert!(press_shortcut(&window, "<Control>c"));
    assert_eq!(clipboard_uris(&window), Some(vec![uri(first)]));
    let picture = descendants::<crate::picture_view::PictureView>(&viewer_widget(&root))
        .into_iter()
        .next()
        .expect("the picture");
    let source = picture
        .observe_controllers()
        .iter::<glib::Object>()
        .flatten()
        .find_map(|controller| controller.downcast::<gtk::DragSource>().ok())
        .expect("the picture's drag source");
    let centre = picture.picture_rect().center();
    let content = source
        .emit_by_name::<Option<gdk::ContentProvider>>(
            "prepare",
            &[&f64::from(centre.x()), &f64::from(centre.y())],
        )
        .expect("a drag of the picture");
    assert_eq!(uris(&content), [uri(first)]);
    window.close();
    run_for(Duration::from_millis(50));
}

/// The visible Share menu under `root`, once `button` opened it.
fn open_menu(root: &gtk::Widget, button: &gtk::Button) -> gtk::PopoverMenu {
    button.emit_clicked();
    run_for(Duration::from_millis(50));
    descendants::<gtk::PopoverMenu>(root)
        .into_iter()
        .find(|menu| menu.is_visible())
        .expect("the Share menu")
}

/// Whether a note shown starts with `text`.
fn note_says(root: &gtk::Widget, text: &str) -> bool {
    descendants::<gtk::Label>(root)
        .iter()
        .any(|label| label.is_drawable() && label.label().starts_with(text))
}

/// Closes `menu`, as a click elsewhere does.
fn close_menu(menu: &gtk::PopoverMenu) {
    menu.popdown();
    run_for(Duration::from_millis(50));
}

/// Where the stand-in `library` wrote the copy of `item`: in a folder of
/// its own under the copies' root, which holds it.
fn assert_copy_of(library: &SmallLibrary, file: &Path, item: &TimelineItem) {
    assert_eq!(
        file.file_name(),
        Some(std::ffi::OsStr::new(&format!("{}.jpg", item.id.0)))
    );
    let folder = file.parent().expect("its folder");
    assert_eq!(
        folder.parent(),
        Some(library.scratch.path().join("shared").as_path())
    );
    assert!(file.is_file(), "the copy waits for its reader");
}

#[gtk::test]
fn the_share_actions_ask_the_desktop_for_what_they_suit() {
    let items = generate_items(20, 7);
    let library = Rc::new(SmallLibrary::new(items));
    let (window, root, desktop) = share_window(Rc::clone(&library));
    let view = shown_timeline(&root);
    let items = view.items();
    let photo = photos(&view)[0] as usize;
    let video = items
        .iter()
        .position(|item| item.kind != MediaKind::Photo)
        .expect("a video");
    // A disabled action does nothing, whatever GTK answers.
    let act = |name: &str| {
        let _ = WidgetExt::activate_action(&window, &format!("selection.{name}"), None);
        run_for(Duration::from_millis(100));
    };
    let asked = || desktop.asked.borrow_mut().drain(..).collect::<Vec<_>>();

    // The Share menu holds the ways to send pictures away, exporting
    // among them, and no "Remove location": Settings have it, on until
    // turned off. E-mail and "Open with…" then get full-size copies
    // without it, the wallpaper the original.
    assert!(share_button(&root).is_none(), "nothing selected");
    click(&view, photo, NONE);
    let menu = open_menu(&root, &share_button(&root).expect("the Share button"));
    for entry in ["Export to a folder…", "Send by email…", "Set as wallpaper…"] {
        assert!(menu_entry(&menu, entry).is_drawable(), "{entry}");
    }
    // Copying and opening elsewhere are the picture's menu's.
    let labels: Vec<String> = descendants::<gtk::Label>(menu.upcast_ref())
        .into_iter()
        .map(|label| label.label().to_string())
        .collect();
    assert!(
        !labels
            .iter()
            .any(|label| label == "Copy" || label == "Open with…")
    );
    assert!(descendants::<gtk::CheckButton>(menu.upcast_ref()).is_empty());
    close_menu(&menu);
    for name in ["email", "open-with", "set-wallpaper"] {
        act(name);
    }
    let asked_now = asked();
    let requests: Vec<&str> = asked_now.iter().map(|(what, _)| *what).collect();
    assert_eq!(requests, ["email", "open with", "wallpaper"]);
    assert_copy_of(&library, &asked_now[0].1[0], &items[photo]);
    assert_copy_of(&library, &asked_now[1].1[0], &items[photo]);
    assert_ne!(asked_now[0].1, asked_now[1].1, "each its own copies");
    assert_eq!(asked_now[2].1, [original(&items[photo])]);
    for (ids, settings) in library.exports.borrow().iter() {
        assert_eq!(ids, &[items[photo].id]);
        assert_eq!(
            (settings.long_edge, settings.quality, settings.metadata),
            (None, COPY_QUALITY, ExportMetadata::WithoutLocation)
        );
    }
    assert_eq!(library.exports.borrow().len(), 2);

    // A video's location cannot be removed: it is left out, and said so.
    click(&view, video, NONE);
    act("set-wallpaper");
    click(&view, photo, CTRL);
    act("open-with");
    act("email");
    let asked_now = asked();
    assert_eq!(asked_now.len(), 1);
    assert_eq!(asked_now[0].0, "email");
    assert_eq!(asked_now[0].1.len(), 1);
    assert_copy_of(&library, &asked_now[0].1[0], &items[photo]);
    assert!(note_says(
        &root,
        "Made 1 copy without location. 1 video left out: Glister cannot remove a video's \
         location."
    ));
    click(&view, video, NONE);
    act("email");
    assert!(asked().is_empty());
    assert!(label_shown(
        &root,
        "1 video left out: Glister cannot remove a video's location. Turn off Remove location \
         in Settings to send it."
    ));

    // Turned off, the originals go, videos included; turned on again,
    // the photo's copy alone.
    click(&view, photo, CTRL);
    switch_setting(&window, "Remove location", false);
    act("email");
    let (first, second) = (photo.min(video), photo.max(video));
    assert_eq!(
        asked(),
        [(
            "email",
            vec![original(&items[first]), original(&items[second])]
        )]
    );
    switch_setting(&window, "Remove location", true);
    act("email");
    assert_eq!(asked()[0].1.len(), 1, "the photo's copy alone");

    // The viewer's Share menu too: the wallpaper is the original, e-mail
    // a copy.
    open_first_photo(&root);
    let viewer = viewer_widget(&root);
    let menu = open_menu(
        &viewer,
        &viewer_share(&root).expect("the viewer's Share button"),
    );
    WidgetExt::activate_action(&menu, "viewer-share.set-wallpaper", None).expect("wallpaper");
    close_menu(&menu);
    let menu = open_menu(
        &viewer,
        &viewer_share(&root).expect("the viewer's Share button"),
    );
    WidgetExt::activate_action(&menu, "viewer-share.email", None).expect("email");
    close_menu(&menu);
    run_for(Duration::from_millis(50));
    let asked_now = asked();
    assert_eq!(asked_now[0], ("wallpaper", vec![original(&items[photo])]));
    assert_eq!(asked_now[1].0, "email");
    assert_copy_of(&library, &asked_now[1].1[0], &items[photo]);
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn copies_the_desktop_refuses_are_removed_at_once() {
    let items = generate_items(20, 7);
    let (window, root, desktop) = share_window(Rc::new(SmallLibrary::new(items)));
    let view = shown_timeline(&root);
    let items = view.items();
    let photo = photos(&view)[0] as usize;
    desktop.refuse.set(true);
    click(&view, photo, NONE);
    WidgetExt::activate_action(&window, "selection.email", None).expect("email");
    run_for(Duration::from_millis(200));
    let asked = desktop.asked.borrow().clone();
    assert_eq!(asked.len(), 1);
    let copy = &asked[0].1[0];
    assert_eq!(
        copy.file_name(),
        Some(std::ffi::OsStr::new(&format!("{}.jpg", items[photo].id.0)))
    );
    assert!(
        !copy.parent().expect("its folder").exists(),
        "nothing will read them"
    );
    assert!(label_shown(&root, "Cannot write an email: refused"));
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn nothing_missing_or_in_the_trash_is_shared() {
    let items = generate_items(20, 7);
    let photos: Vec<usize> = (0..items.len())
        .filter(|&index| items[index].kind == MediaKind::Photo)
        .collect();
    let library = Rc::new(SmallLibrary::new(items.clone()));
    // The timeline's order is the items' own.
    let (gone, kept) = (photos[0], photos[1]);
    library.missing.borrow_mut().insert(
        items[gone].id,
        PathBuf::from("/home/user/Pictures/gone.jpg"),
    );
    let (window, root, desktop) = share_window(Rc::clone(&library));
    let view = shown_timeline(&root);
    assert_eq!(view.items()[gone].id, items[gone].id);
    window.clipboard().set_text("before");

    // One missing among the selection: none of it is shared, but it can
    // be exported, the missing one reported.
    click(&view, kept, NONE);
    assert!(share_button(&root).is_some());
    click(&view, gone, CTRL);
    assert!(share_button(&root).is_some(), "for Export");
    let menu = open_menu(&root, &share_button(&root).expect("the Share button"));
    let shown = |text: &str| {
        descendants::<gtk::Widget>(menu.upcast_ref())
            .into_iter()
            .any(|entry| {
                entry.type_().name() == "GtkModelButton"
                    && entry.is_drawable()
                    && descendants::<gtk::Label>(&entry)
                        .iter()
                        .any(|label| label.label() == text)
            })
    };
    assert!(shown("Export to a folder…"));
    assert!(!shown("Send by email…") && !shown("Copy"));
    close_menu(&menu);
    assert!(!press_shortcut(&window, "<Control>c"));
    press(&view, gone);
    assert!(drag_from(&view, gone).is_none());
    let _ = WidgetExt::activate_action(&window, "selection.email", None);
    run_for(Duration::from_millis(50));
    assert!(desktop.asked.borrow().is_empty());
    assert!(
        !window
            .clipboard()
            .formats()
            .contains_type(gdk::FileList::static_type())
    );

    // Nor in the Trash.
    click(&view, kept, NONE);
    WidgetExt::activate_action(&window, "selection.move-to-trash", None).expect("trash");
    run_for(Duration::from_millis(50));
    choose_in_sidebar(&root, "Trash");
    let trash = shown_timeline(&root);
    click(&trash, 0, NONE);
    assert!(share_button(&root).is_none());
    assert!(!press_shortcut(&window, "<Control>c"));
    trash.emit_by_name::<()>("item-activated", &[&0u32]);
    run_for(Duration::from_millis(100));
    assert!(viewer_share(&root).is_none());
    assert!(!press_shortcut(&window, "<Control>c"));
    assert!(desktop.asked.borrow().is_empty());
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn an_edited_photo_leaves_as_it_is_shown() {
    let items = generate_items(20, 7);
    let library = Rc::new(SmallLibrary::new(items));
    let (window, root, desktop) = share_window(Rc::clone(&library));
    let view = shown_timeline(&root);
    let items = view.items();
    let photos = photos(&view);
    let (edited, plain) = (photos[0] as usize, photos[1] as usize);
    library.edited.borrow_mut().insert(items[edited].id);
    let asked = || desktop.asked.borrow_mut().drain(..).collect::<Vec<_>>();
    let exports = || library.exports.borrow_mut().drain(..).collect::<Vec<_>>();
    switch_setting(&window, "Remove location", false);

    // E-mail: the plain photo's original, then the edited one's copy,
    // its metadata kept.
    click(&view, edited, NONE);
    click(&view, plain, CTRL);
    WidgetExt::activate_action(&window, "selection.email", None).expect("email");
    run_for(Duration::from_millis(200));
    let asked_now = asked();
    assert_eq!(asked_now.len(), 1);
    assert_eq!(asked_now[0].1[0], original(&items[plain]));
    assert_copy_of(&library, &asked_now[0].1[1], &items[edited]);
    let made = exports();
    assert_eq!(made.len(), 1);
    assert_eq!(made[0].0, [items[edited].id]);
    assert_eq!(
        (made[0].1.long_edge, made[0].1.quality, made[0].1.metadata),
        (None, COPY_QUALITY, ExportMetadata::Everything)
    );

    // Ctrl+C offers the files at once, and makes the copy when they are
    // first read, once for every reader.
    assert!(press_shortcut(&window, "<Control>c"));
    let content = window.clipboard().content().expect("the files");
    assert!(exports().is_empty(), "nothing read yet");
    let read = read_uris(&content);
    assert_eq!(read[0], uri(&items[plain]));
    assert_copy_of(&library, &path_of(&read[1]), &items[edited]);
    assert_eq!(read_uris(&content), read);
    assert_eq!(uris(&content), read);
    assert_eq!(exports().len(), 1);

    // A drag from the edited photo, alone selected, too.
    click(&view, edited, NONE);
    let gesture = press(&view, edited);
    let content = drag_from(&view, edited).expect("a drag");
    gesture.emit_by_name::<()>("cancel", &[&None::<gdk::EventSequence>]);
    release(&view, &gesture, edited);
    let read = read_uris(&content);
    assert_eq!(read.len(), 1);
    assert_copy_of(&library, &path_of(&read[0]), &items[edited]);

    // The wallpaper: a copy.
    WidgetExt::activate_action(&window, "selection.set-wallpaper", None).expect("wallpaper");
    run_for(Duration::from_millis(200));
    let asked_now = asked();
    assert_eq!(asked_now[0].0, "wallpaper");
    assert_copy_of(&library, &asked_now[0].1[0], &items[edited]);
    window.close();
    run_for(Duration::from_millis(50));
}
