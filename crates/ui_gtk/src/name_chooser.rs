// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Who is this, which album, or which tag? A popover with a name field
//! over a list of names: type to narrow the list, pick one, or press Enter
//! on a new name. A name may come with a dimmed detail, such as the tags a
//! tag sits under, which typing does not match.

use std::rc::Rc;

use gtk::{glib, prelude::*};

use crate::people_source::{Person, PersonId};

#[derive(Clone, Debug, PartialEq)]
pub enum Choice<T> {
    /// One of those listed: a person, an album.
    Existing(T),
    /// A name none of them has yet.
    New(String),
}

/// Whether `name` is `typed`, ignoring case and surrounding spaces.
fn same_name(name: &str, typed: &str) -> bool {
    name.to_lowercase() == typed.trim().to_lowercase()
}

/// What Enter on `typed` chooses among `entries`: the one of exactly that
/// name, else the one of that name in another case, else a new one if
/// `allow_new`. Several of that name (two tags "Paris" in different
/// places) choose nothing: the list shows them, for the user to pick one.
pub fn choice_for<T: Copy>(
    entries: &[(T, String)],
    typed: &str,
    allow_new: bool,
) -> Option<Choice<T>> {
    let name = typed.trim();
    let exact: Vec<&T> = entries
        .iter()
        .filter(|(_, known)| known == name)
        .map(|(id, _)| id)
        .collect();
    let named = if exact.is_empty() {
        entries
            .iter()
            .filter(|(_, known)| same_name(known, typed))
            .map(|(id, _)| id)
            .collect()
    } else {
        exact
    };
    match named[..] {
        [id] => Some(Choice::Existing(*id)),
        [] => (allow_new && !name.is_empty()).then(|| Choice::New(name.to_owned())),
        _ => None,
    }
}

/// Who is this? Opens the chooser under `anchor`, listing `people`; a new
/// name is a choice when `allow_new`.
pub fn choose_person(
    anchor: &impl IsA<gtk::Widget>,
    people: Vec<Person>,
    allow_new: bool,
    on_choice: impl Fn(Choice<PersonId>) + 'static,
) {
    let placeholder = if allow_new {
        "Name, or someone below"
    } else {
        "Search people"
    };
    let entries = people
        .into_iter()
        .map(|person| (person.id, person.name))
        .collect();
    choose(anchor, entries, placeholder, allow_new, on_choice);
}

/// Opens the chooser under `anchor`, listing the names of `entries`, the
/// field showing `placeholder`. `on_choice` gets the choice; closing it
/// otherwise chooses nothing. Returns the chooser, open.
pub fn choose<T: Copy + 'static>(
    anchor: &impl IsA<gtk::Widget>,
    entries: Vec<(T, String)>,
    placeholder: &str,
    allow_new: bool,
    on_choice: impl Fn(Choice<T>) + 'static,
) -> gtk::Popover {
    let details = vec![None; entries.len()];
    choose_with_details(anchor, entries, details, placeholder, allow_new, on_choice)
}

/// [`choose`], each entry's name followed by its detail, if any, dimmed.
/// Returns the chooser, open.
pub fn choose_with_details<T: Copy + 'static>(
    anchor: &impl IsA<gtk::Widget>,
    entries: Vec<(T, String)>,
    details: Vec<Option<String>>,
    placeholder: &str,
    allow_new: bool,
    on_choice: impl Fn(Choice<T>) + 'static,
) -> gtk::Popover {
    let on_choice = Rc::new(on_choice);
    let entry = gtk::SearchEntry::new();
    entry.set_placeholder_text(Some(placeholder));
    let list = gtk::ListBox::new();
    list.add_css_class("name-list");
    list.set_selection_mode(gtk::SelectionMode::None);
    for ((_, name), detail) in entries.iter().zip(&details) {
        let label = gtk::Label::new(Some(name));
        label.set_xalign(0.0);
        let content = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        content.append(&label);
        if let Some(detail) = detail {
            let detail = gtk::Label::new(Some(detail));
            detail.add_css_class("dim-label");
            detail.set_xalign(0.0);
            detail.set_ellipsize(gtk::pango::EllipsizeMode::Start);
            content.append(&detail);
        }
        let row = gtk::ListBoxRow::new();
        row.set_child(Some(&content));
        list.append(&row);
    }
    let scroller = gtk::ScrolledWindow::new();
    scroller.set_child(Some(&list));
    scroller.set_propagate_natural_height(true);
    scroller.set_max_content_height(320);
    scroller.set_hscrollbar_policy(gtk::PolicyType::Never);
    scroller.set_visible(!entries.is_empty());

    let content = gtk::Box::new(gtk::Orientation::Vertical, 6);
    content.set_size_request(260, -1);
    content.append(&entry);
    content.append(&scroller);

    let popover = gtk::Popover::new();
    popover.add_css_class("name-chooser");
    popover.set_child(Some(&content));
    popover.set_parent(anchor);
    popover.connect_closed(|popover| {
        let popover = popover.clone();
        // After GTK is done closing it.
        glib::idle_add_local_once(move || popover.unparent());
    });

    let entries = Rc::new(entries);
    let filter_entry = entry.clone();
    let filter_entries = Rc::clone(&entries);
    list.set_filter_func(move |row| {
        let typed = filter_entry.text().trim().to_lowercase();
        filter_entries
            .get(row.index() as usize)
            .is_some_and(|(_, name)| name.to_lowercase().contains(&typed))
    });
    let filtered = list.clone();
    entry.connect_search_changed(move |_| filtered.invalidate_filter());
    // The search field takes Esc for itself: it closes the chooser, as Esc
    // closes any popover.
    let closing = popover.clone();
    entry.connect_stop_search(move |_| closing.popdown());

    let chosen = {
        let popover = popover.clone();
        move |choice: Choice<T>| {
            popover.popdown();
            on_choice(choice);
        }
    };
    let chosen = Rc::new(chosen);
    let row_chosen = Rc::clone(&chosen);
    let row_entries = Rc::clone(&entries);
    list.connect_row_activated(move |_, row| {
        if let Some((id, _)) = row_entries.get(row.index() as usize) {
            row_chosen(Choice::Existing(*id));
        }
    });
    entry.connect_activate(move |entry| {
        if let Some(choice) = choice_for(&entries, &entry.text(), allow_new) {
            chosen(choice);
        }
    });
    popover.popup();
    entry.grab_focus();
    popover
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enter_picks_the_one_of_that_name_or_a_new_one() {
        let people = [
            (PersonId(1), "Ada".to_owned()),
            (PersonId(2), "Grace".to_owned()),
        ];
        assert_eq!(
            choice_for(&people, " grace ", true),
            Some(Choice::Existing(PersonId(2)))
        );
        assert_eq!(
            choice_for(&people, "Alan ", true),
            Some(Choice::New("Alan".to_owned()))
        );
        assert_eq!(choice_for(&people, "Alan", false), None);
        assert_eq!(choice_for(&people, "  ", true), None);
    }

    #[test]
    fn enter_prefers_the_name_typed_exactly_over_another_case() {
        let albums = [(1, "Trip".to_owned()), (2, "trip".to_owned())];
        assert_eq!(choice_for(&albums, "trip", true), Some(Choice::Existing(2)));
        assert_eq!(
            choice_for(&albums, "Trip ", true),
            Some(Choice::Existing(1))
        );
        // Neither is typed exactly: the user picks one.
        assert_eq!(choice_for(&albums, "TRIP", true), None);
    }

    #[test]
    fn enter_on_a_name_several_have_chooses_none_of_them() {
        // "Paris" in France and in Texas.
        let tags = [
            (1, "Paris".to_owned()),
            (2, "Paris".to_owned()),
            (3, "Lyon".to_owned()),
        ];
        assert_eq!(choice_for(&tags, "Paris", true), None);
        assert_eq!(choice_for(&tags, "paris", true), None);
        assert_eq!(choice_for(&tags, "lyon", true), Some(Choice::Existing(3)));
    }
}
