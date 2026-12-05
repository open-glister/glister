// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! What a screen reader is given (#18): every icon-only button has a
//! name, the same text as its tooltip; the timelines and the viewer's
//! picture are named by the header's title; the keyboard reaches the
//! viewer's header after it hides. These check what GTK hands to a screen
//! reader; listening to the views with Orca remains a check by hand.

use std::{rc::Rc, time::Duration};

use gtk::{
    gdk,
    glib::{self, translate::IntoGlib},
    prelude::*,
};

use super::{
    CTRL, FakePeople, NONE, SmallLibrary, button_labelled, choose_in_sidebar, click, descendants,
    generate_items, open_first_photo, open_people, people_window_with, press_escape, run_for,
    shown_timeline,
};
use crate::{
    glass::GlassFrame,
    picture_view::PictureView,
    source::{HeavyItem, MediaKind},
};

/// Whether `control` shows text: its own label, or a label inside it.
fn shows_text(control: &gtk::Widget) -> bool {
    let label = control
        .downcast_ref::<gtk::Button>()
        .and_then(gtk::Button::label)
        .or_else(|| {
            control
                .downcast_ref::<gtk::MenuButton>()
                .and_then(gtk::MenuButton::label)
        });
    label.is_some_and(|label| !label.is_empty())
        || descendants::<gtk::Label>(control)
            .iter()
            .any(|label| label.is_drawable() && !label.label().is_empty())
}

/// The buttons, toggles and menu buttons shown under `root` that show no
/// text. A menu button counts once, without its inner button; the
/// window's own buttons are GTK's, which names them.
fn icon_controls(root: &gtk::Widget) -> Vec<gtk::Widget> {
    let mut found = Vec::new();
    let mut stack = vec![root.clone()];
    while let Some(widget) = stack.pop() {
        if !widget.is_drawable() || widget.is::<gtk::WindowControls>() {
            continue;
        }
        let menu = widget.is::<gtk::MenuButton>();
        if (menu || widget.is::<gtk::Button>()) && !shows_text(&widget) {
            found.push(widget.clone());
        }
        if menu {
            continue;
        }
        let mut child = widget.first_child();
        while let Some(current) = child {
            child = current.next_sibling();
            stack.push(current);
        }
    }
    found
}

/// Asserts that every icon-only control shown under `root` has an
/// accessible label and a tooltip, `expected` among them, and returns
/// their names. GTK offers no reader of a label's value: the test sees
/// that it is set, and that its one source, the tooltip
/// ([`crate::header::set_icon_label`]), is not empty.
fn assert_named(root: &gtk::Widget, view: &str, expected: &[&str]) -> Vec<String> {
    let names: Vec<String> = icon_controls(root)
        .iter()
        .map(|control| {
            let tooltip = control.tooltip_text().unwrap_or_default();
            assert!(
                gtk::test_accessible_has_property(control, gtk::AccessibleProperty::Label)
                    && !tooltip.is_empty(),
                "{view}: a {} without text has no name (tooltip {tooltip:?})",
                control.type_().name()
            );
            tooltip.to_string()
        })
        .collect();
    for name in expected {
        assert!(
            names.iter().any(|shown| shown == name),
            "{view}: {name:?} among {names:?}"
        );
    }
    names
}

/// The library behind the views: a few heavy photos and videos.
fn library() -> Rc<SmallLibrary> {
    let mut items = generate_items(20, 7);
    let shown: Vec<usize> = (0..items.len()).filter(|&at| !items[at].hidden).collect();
    for &at in &shown[..2] {
        items[at].kind = MediaKind::Video {
            duration: Duration::from_mins(5),
        };
    }
    let library = Rc::new(SmallLibrary::new(items.clone()));
    let heavy = |kind: fn(&MediaKind) -> bool| -> Vec<HeavyItem> {
        items
            .iter()
            .filter(|item| !item.hidden && kind(&item.kind))
            .take(2)
            .map(|item| HeavyItem {
                id: item.id,
                size: 30_000_000,
                saving: 15_000_000,
            })
            .collect()
    };
    library
        .heavy
        .replace(heavy(|kind| *kind == MediaKind::Photo));
    library
        .heavy_videos
        .replace(heavy(|kind| matches!(kind, MediaKind::Video { .. })));
    library
}

/// Selects the first two items of the timeline shown.
fn select_two(root: &gtk::Widget) {
    let view = shown_timeline(root);
    click(&view, 0, NONE);
    click(&view, 1, CTRL);
}

#[gtk::test]
fn every_icon_only_button_has_a_name() {
    let items = generate_items(20, 7);
    let people = Rc::new(FakePeople::new(&items));
    let (window, root) = people_window_with(Rc::clone(&people), library(), Some(1400));
    let common = [
        "Sidebar",
        "Smaller thumbnails",
        "Larger thumbnails",
        "Search (Ctrl+F)",
        "Main menu",
    ];

    select_two(&root);
    let mut photos = common.to_vec();
    photos.extend(["Select none", "Move to Trash"]);
    assert_named(&root, "Photos", &photos);
    let timeline = shown_timeline(&root);
    assert!(gtk::test_accessible_has_role(
        &timeline,
        gtk::AccessibleRole::Grid
    ));
    assert!(gtk::test_accessible_has_relation(
        &timeline,
        gtk::AccessibleRelation::LabelledBy
    ));

    open_first_photo(&root);
    assert_named(
        &root,
        "the viewer",
        &["Back", "Faces in this photo", "Information"],
    );
    let picture = descendants::<PictureView>(&root)
        .into_iter()
        .find(|picture| picture.is_drawable())
        .expect("the picture");
    assert!(gtk::test_accessible_has_role(
        &picture,
        gtk::AccessibleRole::Img
    ));
    assert!(gtk::test_accessible_has_relation(
        &picture,
        gtk::AccessibleRelation::LabelledBy
    ));
    press_escape(&window);

    for page in ["Heavy pictures", "Heavy videos"] {
        choose_in_sidebar(&root, page);
        select_two(&root);
        assert_named(&root, page, &common);
    }

    open_people(&root);
    button_labelled(&root, "Ada").expect("Ada").emit_clicked();
    run_for(Duration::from_millis(150));
    let mut person = common.to_vec();
    person.push("Back");
    assert_named(&root, "a person's page", &person);
    window.close();
    run_for(Duration::from_millis(50));

    // Narrow, the actions that do not fit fold into "More actions".
    let (window, root) = people_window_with(people, library(), Some(700));
    select_two(&root);
    assert_named(&root, "narrow Photos", &["More actions"]);
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn the_keyboard_reaches_the_viewers_header_after_it_hides() {
    let items = generate_items(20, 7);
    let people = Rc::new(FakePeople::new(&items));
    let (window, root) = people_window_with(people, Rc::new(SmallLibrary::new(items)), None);
    open_first_photo(&root);
    let picture = descendants::<PictureView>(&root)
        .into_iter()
        .find(|picture| picture.is_drawable())
        .expect("the picture");
    let viewer = picture
        .ancestor(GlassFrame::static_type())
        .expect("the viewer");
    let header = descendants::<gtk::WindowHandle>(&viewer)
        .into_iter()
        .next()
        .expect("the viewer's header");
    run_for(Duration::from_millis(1300));
    assert!(!header.is_visible(), "hidden after a second");

    // Tab shows the header first, then GTK moves the focus into it.
    let tab = viewer
        .observe_controllers()
        .iter::<glib::Object>()
        .flatten()
        .filter_map(|controller| controller.downcast::<gtk::EventControllerKey>().ok())
        .find(|controller| controller.propagation_phase() == gtk::PropagationPhase::Capture)
        .expect("the viewer's Tab");
    tab.emit_by_name::<bool>(
        "key-pressed",
        &[
            &gdk::Key::Tab.into_glib(),
            &0u32,
            &gdk::ModifierType::empty(),
        ],
    );
    assert!(header.is_visible(), "Tab shows the header");
    let in_header = || {
        gtk::prelude::GtkWindowExt::focus(&window).is_some_and(|focus| focus.is_ancestor(&header))
    };
    for _ in 0..10 {
        if in_header() {
            break;
        }
        window.child_focus(gtk::DirectionType::TabForward);
    }
    assert!(in_header(), "the focus moves into the header");
    run_for(Duration::from_millis(1300));
    assert!(
        header.is_visible(),
        "kept while it has the keyboard's focus"
    );

    // Once the pointer moves, the focus is a click's: it does not keep it.
    let motion = viewer
        .observe_controllers()
        .iter::<glib::Object>()
        .flatten()
        .find_map(|controller| controller.downcast::<gtk::EventControllerMotion>().ok())
        .expect("the viewer's pointer");
    motion.emit_by_name::<()>("motion", &[&10.0f64, &100.0f64]);
    run_for(Duration::from_millis(1300));
    assert!(!header.is_visible(), "hidden with a click's focus");
    tab.emit_by_name::<bool>(
        "key-pressed",
        &[
            &gdk::Key::Tab.into_glib(),
            &0u32,
            &gdk::ModifierType::empty(),
        ],
    );
    assert!(header.is_visible());

    picture.grab_focus();
    run_for(Duration::from_millis(1300));
    assert!(!header.is_visible(), "hidden once the focus left it");
    window.close();
    run_for(Duration::from_millis(50));
}
