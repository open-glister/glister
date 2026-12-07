// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The header's actions after the maintainer's review (#64): one Add menu
//! for albums and tags, the accent on the faces' main actions, linked
//! groups for the negative face actions and for the person's, set apart
//! by a separator, the thumbnail slider sizing faces, and a person's page
//! opening on the view last chosen.

use std::{cell::Cell, rc::Rc, time::Duration};

use gtk::{glib, prelude::*};

use super::{
    FakePeople, NONE, SmallLibrary, add_from_header, bounds_in, button_labelled, click,
    descendants, header_actions, header_button, menu_entry, open_menu_under, open_people,
    people_window, people_window_of, people_window_with, photos, press_shortcut, run_for,
    select_adas_second_face, shown_timeline, toggle_labelled,
};
use crate::{
    demo::generate_items,
    face_avatar::FaceAvatar,
    header_actions::{HeaderActions, HeaderItem, fitting_icon_button, linked},
    main_window::size_by_notches,
    people_pages::grid_face,
    people_source::{PeopleChange, PersonId},
};

/// The visible popover's anchor: what it points at.
fn open_popover_anchor(root: &gtk::Widget) -> gtk::Widget {
    descendants::<gtk::Popover>(root)
        .into_iter()
        .find(|popover| popover.is_visible())
        .and_then(|popover| popover.parent())
        .expect("an open popover")
}

fn close_popovers(root: &gtk::Widget) {
    for popover in descendants::<gtk::Popover>(root) {
        popover.popdown();
    }
    run_for(Duration::from_millis(50));
}

/// The labels of the entries of the open `menu`, each with its key, in
/// alphabetical order.
fn menu_entries(menu: &gtk::PopoverMenu) -> Vec<String> {
    descendants::<gtk::Widget>(menu.upcast_ref())
        .into_iter()
        .filter(|entry| entry.type_().name() == "GtkModelButton" && entry.is_drawable())
        .map(|entry| {
            let mut labels: Vec<String> = descendants::<gtk::Label>(&entry)
                .iter()
                .filter(|label| label.is_drawable() && !label.label().is_empty())
                .map(|label| label.label().to_string())
                .collect();
            labels.sort();
            labels.join(" ")
        })
        .rev()
        .collect()
}

/// The entries of the "More actions" menu, opened.
fn more_entries(root: &gtk::Widget) -> Vec<gtk::Button> {
    let more = header_actions(root).more();
    more.popup();
    run_for(Duration::from_millis(100));
    descendants::<gtk::Button>(more.popover().expect("the menu").upcast_ref())
        .into_iter()
        .rev()
        .collect()
}

#[gtk::test]
fn the_add_menu_offers_an_album_or_a_tag_from_one_button() {
    let items = generate_items(20, 7);
    // Wide enough for every action on one photo.
    let (window, root) = people_window_of(Rc::new(FakePeople::new(&items)), Some(1800));
    let view = shown_timeline(&root);
    click(&view, photos(&view)[0] as usize, NONE);
    let add = header_button(&root, "Add").expect("Add");
    assert!(add.is_drawable());
    let add: gtk::Widget = add.upcast();

    header_button(&root, "Add").expect("Add").emit_clicked();
    run_for(Duration::from_millis(50));
    assert_eq!(
        menu_entries(&open_menu_under(&root)),
        ["To album…", "Ctrl+T Tag…"]
    );
    close_popovers(&root);

    // Each entry opens its chooser under Add, and the menu closes.
    add_from_header(&root, "To album…");
    assert_eq!(open_popover_anchor(&root), add);
    assert!(
        !descendants::<gtk::PopoverMenu>(&root)
            .iter()
            .any(|menu| menu.is_visible())
    );
    close_popovers(&root);
    add_from_header(&root, "Tag…");
    assert_eq!(open_popover_anchor(&root), add);
    close_popovers(&root);
    // Ctrl+T still tags, from the same place.
    assert!(press_shortcut(&window, "<Control>t"));
    run_for(Duration::from_millis(50));
    assert_eq!(open_popover_anchor(&root), add);
    close_popovers(&root);
    window.close();
    run_for(Duration::from_millis(50));

    // Folded into "More actions", its menu opens from there.
    let (window, root) = people_window_of(Rc::new(FakePeople::new(&items)), Some(1000));
    let view = shown_timeline(&root);
    click(&view, photos(&view)[0] as usize, NONE);
    // The header folds what does not fit at its next layout.
    run_for(Duration::from_millis(100));
    assert!(!header_button(&root, "Add").expect("Add").is_drawable());
    more_entries(&root)
        .into_iter()
        .find(|entry| entry.label().as_deref() == Some("Add"))
        .expect("Add in the menu")
        .emit_clicked();
    run_for(Duration::from_millis(50));
    let more: gtk::Widget = header_actions(&root).more().upcast();
    assert_eq!(open_popover_anchor(&root), more);
    menu_entry(&open_menu_under(&root), "Tag…").emit_by_name::<()>("clicked", &[]);
    run_for(Duration::from_millis(50));
    assert_eq!(open_popover_anchor(&root), more, "the chooser too");
    close_popovers(&root);
    window.close();
    run_for(Duration::from_millis(50));
}

/// The linked group holding the header's button labelled `text`, and the
/// labels of its buttons, in order.
fn linked_group(root: &gtk::Widget, text: &str) -> Vec<String> {
    let group = header_button(root, text)
        .expect(text)
        .parent()
        .filter(|parent| parent.has_css_class("linked"))
        .expect("a linked group");
    descendants::<gtk::Button>(&group)
        .into_iter()
        .map(|button| button.label().unwrap_or_default().to_string())
        .rev()
        .collect()
}

#[gtk::test]
fn face_actions_take_the_accent_and_link_as_the_person_ones_do() {
    let items = generate_items(20, 7);
    let (window, root) = people_window(Rc::new(FakePeople::new(&items)));
    open_people(&root);
    select_adas_second_face(&root);

    let confirm = header_button(&root, "Confirm").expect("Confirm");
    assert!(
        confirm.has_css_class("suggested-action"),
        "Confirm in the accent"
    );
    for text in ["Not them", "Move to…", "Use as main face", "Rename…"] {
        let button = header_button(&root, text).expect(text);
        assert!(!button.has_css_class("suggested-action"), "{text} plain");
    }
    let selection = [
        "Confirm",
        "Not them",
        "Not a face",
        "Ignore",
        "Move to…",
        "Use as main face",
    ];
    assert_eq!(linked_group(&root, "Not a face"), selection);
    assert_eq!(linked_group(&root, "Hide"), ["Rename…", "Merge…", "Hide"]);
    // The count stays with the faces' actions.
    let actions = header_actions(&root);
    let count = descendants::<gtk::Label>(actions.upcast_ref())
        .into_iter()
        .find(|label| label.is_drawable() && label.label() == "1 selected")
        .expect("the count");
    let confirm = header_button(&root, "Confirm").expect("Confirm");
    assert!(confirm.is_drawable());
    assert!(bounds_in(&count, &root).x() < bounds_in(&confirm, &root).x());

    // The person's group folds whole, its buttons all in the menu.
    let person = ["Rename…", "Merge…", "Hide"];
    for text in person {
        assert!(!header_button(&root, text).expect(text).is_drawable());
    }
    let entries = more_entries(&root);
    for text in person {
        assert!(
            entries
                .iter()
                .any(|entry| entry.label().as_deref() == Some(text)),
            "{text} in the menu"
        );
    }
    header_actions(&root).more().popdown();

    // A group's faces: its negative actions are linked too.
    button_labelled(&root, "Back").expect("Back").emit_clicked();
    run_for(Duration::from_millis(100));
    button_labelled(&root, "Grace?")
        .expect("Grace?")
        .emit_clicked();
    run_for(Duration::from_millis(150));
    descendants::<gtk::GridView>(&root)
        .into_iter()
        .find(|grid| grid.is_drawable() && grid.has_css_class("face-grid"))
        .and_then(|grid| grid.model())
        .expect("the group's faces")
        .select_item(0, true);
    run_for(Duration::from_millis(50));
    assert_eq!(linked_group(&root, "Ignore"), ["Not a face", "Ignore"]);
    window.close();
    run_for(Duration::from_millis(50));
}

/// Lays `actions` out `width` wide, then lists which of `widgets` show.
fn shown_at(actions: &HeaderActions, width: i32, widgets: &[&gtk::Widget]) -> Vec<bool> {
    actions.size_allocate(&gtk::Allocation::new(0, 0, width, 34), -1);
    widgets
        .iter()
        .map(|widget| {
            let mut shown = widget.is_visible() && widget.is_child_visible();
            let mut parent = widget.parent();
            while let Some(current) = parent.filter(|parent| !parent.is::<HeaderActions>()) {
                shown &= current.is_child_visible();
                parent = current.parent();
            }
            shown
        })
        .collect()
}

#[gtk::test]
fn a_separator_stands_only_between_items_and_groups_fold_whole() {
    crate::style::install();
    let label = gtk::Label::new(Some("2 selected"));
    let [a, b, c, d, e] =
        ["Alpha", "Bravo", "Charlie", "Delta", "Echo"].map(gtk::Button::with_label);
    let separator = HeaderItem::separator();
    let actions = HeaderActions::default();
    actions.set_items(vec![
        HeaderItem::Pinned(label.clone().upcast()),
        HeaderItem::Button(a.clone()),
        HeaderItem::Group(linked(&[&b, &c])),
        separator.clone(),
        HeaderItem::Group(linked(&[&d, &e])),
    ]);
    let window = gtk::Window::new();
    window.set_child(Some(&actions));
    window.present();
    run_for(Duration::from_millis(100));
    let width = |widget: &gtk::Widget| widget.measure(gtk::Orientation::Horizontal, -1).1;
    let more: gtk::Widget = actions.more().upcast();
    let (bc, de) = (b.parent().expect("BC"), d.parent().expect("DE"));
    let sep = separator.widget().clone();
    let widgets = [
        &a.clone().upcast(),
        &b.clone().upcast(),
        &c.clone().upcast(),
        &sep,
        &d.clone().upcast(),
        &e.clone().upcast(),
        &more,
    ];
    let spacing = 6;
    let (l, a_w, s, m) = (
        width(label.upcast_ref()),
        width(a.upcast_ref()),
        width(&sep),
        width(&more),
    );

    // Room for all: the separator between the groups, no menu.
    let all = actions.measure(gtk::Orientation::Horizontal, -1).1;
    assert_eq!(all, l + a_w + width(&bc) + s + width(&de) + 4 * spacing);
    assert_eq!(
        shown_at(&actions, all, &widgets),
        [true, true, true, true, true, true, false]
    );
    // The last group folds whole; the separator stays before the menu.
    let room = l + a_w + width(&bc) + s + m + 4 * spacing + 2;
    assert_eq!(
        shown_at(&actions, room, &widgets),
        [true, true, true, true, false, false, true]
    );
    // The first group folds too: the menu holds both sides, so no
    // separator.
    let room = l + a_w + s + m + 3 * spacing + 2;
    assert_eq!(
        shown_at(&actions, room, &widgets),
        [true, false, false, false, false, false, true]
    );
    // Nothing shown on one side: no separator.
    de.set_visible(false);
    assert!(!shown_at(&actions, all, &widgets)[3], "nothing after it");
    de.set_visible(true);
    for widget in [label.upcast_ref::<gtk::Widget>(), a.upcast_ref(), &bc] {
        widget.set_visible(false);
    }
    assert!(!shown_at(&actions, all, &widgets)[3], "nothing before it");
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn a_short_label_shows_before_its_group_folds() {
    crate::style::install();
    let label = gtk::Label::new(Some("2 selected"));
    let suggest = fitting_icon_button(
        "glister-sparkles-symbolic",
        "Find suggestions",
        "Suggestions",
    );
    let rename = gtk::Button::with_label("Rename…");
    let group = linked(&[&suggest, &rename]);
    let actions = HeaderActions::default();
    actions.set_items(vec![
        HeaderItem::Pinned(label.clone().upcast()),
        HeaderItem::Group(group.clone()),
    ]);
    let window = gtk::Window::new();
    window.set_child(Some(&actions));
    window.present();
    run_for(Duration::from_millis(100));
    let labels = descendants::<gtk::Label>(suggest.upcast_ref());
    let shown = |text: &str| {
        labels
            .iter()
            .any(|label| label.label() == text && label.is_child_visible())
    };
    let group_widget: gtk::Widget = group.clone().upcast();
    let more: gtk::Widget = actions.more().upcast();
    let (first, natural, _, _) = group.measure(gtk::Orientation::Horizontal, -1);
    // Its minimum is its first button, short: the others may fold.
    let short_width = |button: &gtk::Button| button.measure(gtk::Orientation::Horizontal, -1).0;
    assert_eq!(first, short_width(&suggest));
    let minimum = short_width(&suggest) + short_width(&rename);
    assert!(minimum < natural);

    let all = actions.measure(gtk::Orientation::Horizontal, -1).1;
    assert_eq!(
        shown_at(&actions, all, &[&group_widget, &more]),
        [true, false]
    );
    assert!(shown("Find suggestions") && !shown("Suggestions"));
    // Short of room: the short label, before anything folds.
    assert_eq!(
        shown_at(&actions, all - 1, &[&group_widget, &more]),
        [true, false]
    );
    assert!(shown("Suggestions") && !shown("Find suggestions"));
    // Shorter still: the group's last button folds first, its first
    // stays, followed by the menu.
    let short = all - (natural - minimum);
    let (suggest_widget, rename_widget): (gtk::Widget, gtk::Widget) =
        (suggest.clone().upcast(), rename.clone().upcast());
    let parts = [&group_widget, &suggest_widget, &rename_widget, &more];
    assert_eq!(
        shown_at(&actions, short - 1, &parts),
        [true, true, false, true]
    );
    let menu_entries = || {
        actions.more().popup();
        run_for(Duration::from_millis(50));
        let popover = actions.more().popover().expect("the menu");
        let entries: Vec<String> = descendants::<gtk::Button>(popover.upcast_ref())
            .iter()
            .rev()
            .map(|entry| entry.label().unwrap_or_default().to_string())
            .collect();
        actions.more().popdown();
        entries
    };
    assert_eq!(menu_entries(), ["Rename…"]);
    // Room for the menu alone: the whole group in it, named in full.
    let width = |widget: &gtk::Widget| widget.measure(gtk::Orientation::Horizontal, -1).1;
    let bare = width(label.upcast_ref()) + width(&more) + 6;
    assert_eq!(
        shown_at(&actions, bare, &parts),
        [false, false, false, true]
    );
    assert_eq!(menu_entries(), ["Find suggestions", "Rename…"]);

    // A group that folds leaves room: the label shown is whole again.
    let delete = gtk::Button::with_label("Delete tag…");
    actions.set_items(vec![
        HeaderItem::Pinned(label.clone().upcast()),
        HeaderItem::Group(group.clone()),
        HeaderItem::Group(linked(&[&delete])),
    ]);
    let room = width(label.upcast_ref()) + natural + width(&more) + 2 * 6;
    assert_eq!(
        shown_at(&actions, room, &[&group_widget, &more]),
        [true, true]
    );
    assert!(shown("Find suggestions") && !shown("Suggestions"));
    window.close();
    run_for(Duration::from_millis(50));
}

/// The widths of the faces drawn in the grid shown.
fn face_widths(root: &gtk::Widget) -> Vec<i32> {
    let grid = descendants::<gtk::GridView>(root)
        .into_iter()
        .find(|grid| grid.is_drawable() && grid.has_css_class("face-grid"))
        .expect("a grid of faces");
    descendants::<FaceAvatar>(grid.upcast_ref())
        .into_iter()
        .filter(|avatar| avatar.is_drawable())
        .map(|avatar| avatar.width())
        .collect()
}

#[gtk::test]
fn the_thumbnail_slider_sizes_the_faces_of_every_grid() {
    assert_eq!(grid_face(72.0), 64, "the slider's smallest");
    assert_eq!(grid_face(140.0), 96, "its default");
    assert_eq!(grid_face(360.0), 200, "its largest");

    let items = generate_items(20, 7);
    let (window, root) = people_window(Rc::new(FakePeople::new(&items)));
    let scale = descendants::<gtk::Scale>(&root)
        .into_iter()
        .find(|scale| scale.is_drawable())
        .expect("the thumbnail size");
    open_people(&root);
    select_adas_second_face(&root);
    assert!(scale.is_drawable(), "the size shows with the faces");
    assert_eq!(face_widths(&root), [96, 96]);
    scale.set_value(360.0);
    run_for(Duration::from_millis(100));
    assert_eq!(face_widths(&root), [200, 200]);

    button_labelled(&root, "Back").expect("Back").emit_clicked();
    run_for(Duration::from_millis(100));
    button_labelled(&root, "Grace?")
        .expect("Grace?")
        .emit_clicked();
    run_for(Duration::from_millis(150));
    assert!(scale.is_drawable(), "the size shows with a group's faces");
    assert!(
        !toggle_labelled_shown(&root, "Mosaic"),
        "the style does not, for faces"
    );
    assert_eq!(face_widths(&root), [200, 200]);
    scale.set_value(72.0);
    run_for(Duration::from_millis(100));
    assert_eq!(face_widths(&root), [64, 64]);
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn ctrl_and_the_wheel_size_the_thumbnails_as_the_slider_does() {
    let items = generate_items(20, 7);
    let (window, root) = people_window(Rc::new(FakePeople::new(&items)));
    let scale = descendants::<gtk::Scale>(&root)
        .into_iter()
        .find(|scale| scale.is_drawable())
        .expect("the thumbnail size");
    let pages = descendants::<gtk::Stack>(&root)
        .into_iter()
        .find(|stack| stack.has_css_class("pages"))
        .expect("the pages");
    let scroll = pages
        .observe_controllers()
        .iter::<glib::Object>()
        .flatten()
        .find_map(|controller| controller.downcast::<gtk::EventControllerScroll>().ok())
        .expect("the pages' scrolling");
    assert_eq!(
        scroll.propagation_phase(),
        gtk::PropagationPhase::Capture,
        "before the page scrolls"
    );
    let wired = glib::subclass::signal::SignalId::lookup(
        "scroll",
        gtk::EventControllerScroll::static_type(),
    )
    .is_some_and(|signal| glib::signal::signal_has_handler_pending(&scroll, signal, None, false));
    assert!(wired, "it sizes on scrolling");
    assert_eq!(scale.value(), 140.0);
    assert!(
        !scroll.emit_by_name::<bool>("scroll", &[&0.0f64, &-1.0f64]),
        "without Ctrl, the page scrolls"
    );
    assert_eq!(scale.value(), 140.0);

    let pending = Cell::new(0.0);
    let notches = |notches: f64| size_by_notches(&scale, &pending, true, notches);
    assert_eq!(
        notches(-1.0),
        glib::Propagation::Stop,
        "the page does not scroll"
    );
    assert_eq!(scale.value(), 164.0, "up enlarges them by a step");
    notches(2.0);
    assert_eq!(scale.value(), 116.0, "down shrinks them");
    notches(-0.5);
    assert_eq!(scale.value(), 116.0, "half a notch waits for the next");
    notches(-0.5);
    assert_eq!(scale.value(), 140.0);
    window.close();
    run_for(Duration::from_millis(50));
}

/// Whether the toggle labelled `text` is drawn.
fn toggle_labelled_shown(root: &gtk::Widget, text: &str) -> bool {
    descendants::<gtk::ToggleButton>(root)
        .iter()
        .any(|toggle| toggle.is_drawable() && toggle.label().as_deref() == Some(text))
}

/// Opens the person named `name` from People.
fn open_person(root: &gtk::Widget, name: &str) {
    open_people(root);
    button_labelled(root, name).expect(name).emit_clicked();
    run_for(Duration::from_millis(150));
}

/// Whether the Photos and Faces toggles are active.
fn switch_state(root: &gtk::Widget) -> (bool, bool) {
    (
        toggle_labelled(root, "Photos").is_active(),
        toggle_labelled(root, "Faces").is_active(),
    )
}

#[gtk::test]
fn a_persons_page_opens_on_the_view_last_chosen() {
    let items = generate_items(20, 7);
    let library = Rc::new(SmallLibrary::new(items.clone()));
    let (window, root) =
        people_window_with(Rc::new(FakePeople::new(&items)), Rc::clone(&library), None);
    open_person(&root, "Ada");
    assert_eq!(switch_state(&root), (true, false), "Photos at first");

    toggle_labelled(&root, "Faces").set_active(true);
    run_for(Duration::from_millis(50));
    assert!(library.person_page_faces.get(), "stored");
    open_person(&root, "Grace");
    assert_eq!(switch_state(&root), (false, true), "Faces, as last chosen");
    assert!(
        descendants::<gtk::GridView>(&root)
            .iter()
            .any(|grid| grid.is_drawable() && grid.has_css_class("face-grid")),
        "their faces shown"
    );

    toggle_labelled(&root, "Photos").set_active(true);
    run_for(Duration::from_millis(50));
    assert!(!library.person_page_faces.get(), "stored");
    open_person(&root, "Ada");
    assert_eq!(switch_state(&root), (true, false));
    window.close();
    run_for(Duration::from_millis(50));

    // The next run opens on the view stored.
    library.person_page_faces.set(true);
    let (window, root) = people_window_with(Rc::new(FakePeople::new(&items)), library, None);
    open_person(&root, "Ada");
    assert_eq!(switch_state(&root), (false, true));
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn face_actions_follow_the_selection_and_the_automatic_main_face_stays_in_the_menu() {
    let items = generate_items(20, 7);
    let people = Rc::new(FakePeople::new(&items));
    // Wide enough for every action in the row.
    let (window, root) = people_window_of(Rc::clone(&people), Some(1900));
    open_people(&root);
    button_labelled(&root, "Ada").expect("Ada").emit_clicked();
    run_for(Duration::from_millis(150));
    toggle_labelled(&root, "Faces").set_active(true);
    run_for(Duration::from_millis(100));
    let faces = ["Confirm", "Not them", "Not a face", "Ignore", "Move to…"];

    // Nothing selected: no action on faces.
    for text in faces.iter().chain(&["Use as main face"]) {
        assert!(header_button(&root, text).is_none(), "{text} hidden");
    }
    assert!(header_button(&root, "Rename…").is_some_and(|button| button.is_drawable()));

    // One face: every action, "Use as main face" included.
    let selection = descendants::<gtk::GridView>(&root)
        .into_iter()
        .find(|grid| grid.is_drawable() && grid.has_css_class("face-grid"))
        .and_then(|grid| grid.model())
        .expect("Ada's faces");
    selection.select_item(1, true);
    run_for(Duration::from_millis(100));
    for text in faces.iter().chain(&["Use as main face"]) {
        assert!(
            header_button(&root, text).is_some_and(|button| button.is_drawable()),
            "{text} shown"
        );
    }

    // Two faces: one cannot stand for the person.
    selection.select_item(0, false);
    run_for(Duration::from_millis(100));
    for text in faces {
        assert!(header_button(&root, text).is_some(), "{text} shown");
    }
    assert!(header_button(&root, "Use as main face").is_none());

    // The way back to the automatic choice, once a face is chosen, is in
    // "More actions" only, even with room in the row.
    selection.select_item(1, true);
    run_for(Duration::from_millis(100));
    header_button(&root, "Use as main face")
        .expect("Use as main face")
        .emit_clicked();
    run_for(Duration::from_millis(150));
    let automatic = header_button(&root, "Use automatic main face").expect("automatic");
    assert!(!automatic.is_drawable());
    assert!(header_actions(&root).more().is_drawable());
    more_entries(&root)
        .into_iter()
        .find(|entry| entry.label().as_deref() == Some("Use automatic main face"))
        .expect("in the menu")
        .emit_clicked();
    run_for(Duration::from_millis(150));
    assert_eq!(
        people.changes.borrow().last(),
        Some(&PeopleChange::MainFace {
            person: PersonId(1),
            face: None,
        })
    );
    window.close();
    run_for(Duration::from_millis(50));
}
