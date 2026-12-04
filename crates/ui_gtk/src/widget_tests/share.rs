// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Sharing: a drag from a selected picture offers the selection's
//! originals and leaves the selection as it was; Ctrl+C copies them, from
//! the timeline or the viewer; "Send by email…", "Open with…" and "Set as
//! wallpaper…" ask the desktop, here a stand-in that only records; and
//! nothing in the Trash or whose original is missing is shared.

use std::{cell::RefCell, path::PathBuf, rc::Rc, time::Duration};

use gtk::{gdk, gio, glib, prelude::*};

use super::{
    CTRL, NONE, SmallLibrary, choose_in_sidebar, click, controller, descendants, generate_items,
    header_button, open_first_photo, photos, press_shortcut, run_for, selected, shown_timeline,
    test_application, tile_centre, viewer_widget,
};
use crate::{
    share::Desktop,
    source::{LocalFuture, MediaKind, TimelineItem},
    timeline_view::TimelineView,
};

/// A desktop that records what it is asked, and does nothing.
#[derive(Default)]
pub(super) struct RecordingDesktop {
    /// Each request, by name, with its files.
    asked: RefCell<Vec<(&'static str, Vec<PathBuf>)>>,
}

impl RecordingDesktop {
    fn record(&self, what: &'static str, files: Vec<PathBuf>) -> LocalFuture<Result<(), String>> {
        self.asked.borrow_mut().push((what, files));
        Box::pin(std::future::ready(Ok(())))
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

    fn set_wallpaper(
        &self,
        _parent: Option<gtk::Window>,
        file: PathBuf,
    ) -> LocalFuture<Result<(), String>> {
        self.record("wallpaper", vec![file])
    }
}

/// The main window over `library`, sharing with a recording desktop.
fn share_window(
    library: Rc<SmallLibrary>,
) -> (gtk::ApplicationWindow, gtk::Widget, Rc<RecordingDesktop>) {
    crate::style::install();
    let desktop = Rc::new(RecordingDesktop::default());
    let window = crate::main_window::build_with(
        &test_application(),
        library,
        None,
        None,
        None,
        Rc::new(crate::video_player::preview),
        Rc::clone(&desktop) as _,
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
        .find(|button| button.is_visible() && button.label().as_deref() == Some("Share"))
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

#[gtk::test]
fn the_share_actions_ask_the_desktop_for_what_they_suit() {
    let items = generate_items(20, 7);
    let (window, root, desktop) = share_window(Rc::new(SmallLibrary::new(items)));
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
        run_for(Duration::from_millis(50));
    };

    assert!(share_button(&root).is_none(), "nothing selected");
    click(&view, photo, NONE);
    share_button(&root)
        .expect("the Share button")
        .emit_clicked();
    run_for(Duration::from_millis(50));
    let menu = descendants::<gtk::PopoverMenu>(&root)
        .into_iter()
        .find(|menu| menu.is_visible())
        .expect("the Share menu");
    menu.popdown();
    run_for(Duration::from_millis(50));
    for name in ["email", "open-with", "set-wallpaper"] {
        act(name);
    }
    let one = vec![original(&items[photo])];
    assert_eq!(
        *desktop.asked.borrow(),
        [
            ("email", one.clone()),
            ("open with", one.clone()),
            ("wallpaper", one)
        ]
    );

    // A video is no wallpaper; several items open with nothing, but go
    // by email together.
    desktop.asked.borrow_mut().clear();
    click(&view, video, NONE);
    act("set-wallpaper");
    click(&view, photo, CTRL);
    act("open-with");
    act("email");
    let (first, second) = (photo.min(video), photo.max(video));
    assert_eq!(
        *desktop.asked.borrow(),
        [(
            "email",
            vec![original(&items[first]), original(&items[second])]
        )]
    );

    // The viewer's Share menu asks for the picture shown.
    desktop.asked.borrow_mut().clear();
    open_first_photo(&root);
    viewer_share(&root)
        .expect("the viewer's Share button")
        .emit_clicked();
    run_for(Duration::from_millis(50));
    let menu = descendants::<gtk::PopoverMenu>(&viewer_widget(&root))
        .into_iter()
        .find(|menu| menu.is_visible())
        .expect("the viewer's Share menu");
    WidgetExt::activate_action(&menu, "viewer-share.set-wallpaper", None).expect("wallpaper");
    run_for(Duration::from_millis(50));
    assert_eq!(
        *desktop.asked.borrow(),
        [("wallpaper", vec![original(&items[photo])])]
    );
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

    // One missing among the selection: none of it is shared.
    click(&view, kept, NONE);
    assert!(share_button(&root).is_some());
    click(&view, gone, CTRL);
    assert!(share_button(&root).is_none());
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
