// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Who is this? A popover with a name field over the list of people: type
//! to narrow the list, pick someone, or press Enter on a new name.

use std::rc::Rc;

use gtk::{glib, prelude::*};

use crate::people_source::{Person, PersonId};

#[derive(Clone, Debug, PartialEq)]
pub enum Choice {
    Person(PersonId),
    /// A name nobody has yet.
    New(String),
}

/// Whether `name` is `person`'s, ignoring case and surrounding spaces.
fn same_name(person: &Person, name: &str) -> bool {
    person.name.to_lowercase() == name.trim().to_lowercase()
}

/// What Enter on `typed` chooses among `people`: someone of that name,
/// else a new person if `allow_new`.
pub fn choice_for(people: &[Person], typed: &str, allow_new: bool) -> Option<Choice> {
    if let Some(person) = people.iter().find(|person| same_name(person, typed)) {
        return Some(Choice::Person(person.id));
    }
    let name = typed.trim();
    (allow_new && !name.is_empty()).then(|| Choice::New(name.to_owned()))
}

/// Opens the chooser under `anchor`, listing `people`. `on_choice` gets
/// the choice; closing it otherwise chooses nothing.
pub fn choose(
    anchor: &impl IsA<gtk::Widget>,
    people: Vec<Person>,
    allow_new: bool,
    on_choice: impl Fn(Choice) + 'static,
) {
    let on_choice = Rc::new(on_choice);
    let entry = gtk::SearchEntry::new();
    entry.set_placeholder_text(Some(if allow_new {
        "Name, or someone below"
    } else {
        "Search people"
    }));
    let list = gtk::ListBox::new();
    list.add_css_class("name-list");
    list.set_selection_mode(gtk::SelectionMode::None);
    for person in &people {
        let label = gtk::Label::new(Some(&person.name));
        label.set_xalign(0.0);
        let row = gtk::ListBoxRow::new();
        row.set_child(Some(&label));
        list.append(&row);
    }
    let scroller = gtk::ScrolledWindow::new();
    scroller.set_child(Some(&list));
    scroller.set_propagate_natural_height(true);
    scroller.set_max_content_height(320);
    scroller.set_hscrollbar_policy(gtk::PolicyType::Never);
    scroller.set_visible(!people.is_empty());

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

    let people = Rc::new(people);
    let filter_entry = entry.clone();
    let filter_people = Rc::clone(&people);
    list.set_filter_func(move |row| {
        let typed = filter_entry.text().trim().to_lowercase();
        filter_people
            .get(row.index() as usize)
            .is_some_and(|person| person.name.to_lowercase().contains(&typed))
    });
    let filtered = list.clone();
    entry.connect_search_changed(move |_| filtered.invalidate_filter());

    let chosen = {
        let popover = popover.clone();
        move |choice: Choice| {
            popover.popdown();
            on_choice(choice);
        }
    };
    let chosen = Rc::new(chosen);
    let row_chosen = Rc::clone(&chosen);
    let row_people = Rc::clone(&people);
    list.connect_row_activated(move |_, row| {
        if let Some(person) = row_people.get(row.index() as usize) {
            row_chosen(Choice::Person(person.id));
        }
    });
    entry.connect_activate(move |entry| {
        if let Some(choice) = choice_for(&people, &entry.text(), allow_new) {
            chosen(choice);
        }
    });
    popover.popup();
    entry.grab_focus();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn person(id: u64, name: &str) -> Person {
        Person {
            id: PersonId(id),
            name: name.to_owned(),
            hidden: false,
            photos: 1,
            cover: None,
            cover_chosen: false,
        }
    }

    #[test]
    fn enter_picks_someone_of_that_name_or_a_new_person() {
        let people = [person(1, "Ada"), person(2, "Grace")];
        assert_eq!(
            choice_for(&people, " grace ", true),
            Some(Choice::Person(PersonId(2)))
        );
        assert_eq!(
            choice_for(&people, "Alan ", true),
            Some(Choice::New("Alan".to_owned()))
        );
        assert_eq!(choice_for(&people, "Alan", false), None);
        assert_eq!(choice_for(&people, "  ", true), None);
    }
}
