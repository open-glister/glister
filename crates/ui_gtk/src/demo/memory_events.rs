// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Events kept in memory, for one run: the demo's, made from the gaps
//! between its outings, and the tests'. They follow the library's rules:
//! an event is listed by the items the timeline shows (out of the Trash,
//! not hidden), with its key item as cover while shown, else its earliest.

use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
};

use super::MemoryTrash;
use crate::source::{Event, EventId, ItemId, LibraryChange, MediaKind, TimelineItem};

/// A gap longer than this between two dated items starts another event.
const EVENT_GAP_SECONDS: i64 = 4 * 3600;

/// Names given to some of the demo's events; the others show their date.
const DEMO_NAMES: [&str; 6] = [
    "Beach day",
    "Birthday",
    "Hiking",
    "Market",
    "Picnic",
    "Garden party",
];

struct MemoryEvent {
    id: EventId,
    name: Option<String>,
    key: Option<ItemId>,
    items: Vec<ItemId>,
}

#[derive(Default)]
pub(crate) struct MemoryEvents {
    events: RefCell<Vec<MemoryEvent>>,
}

impl MemoryEvents {
    /// The demo's events: each run of dated items of `library` without a
    /// gap of more than a few hours; one in five named.
    pub fn by_gaps(library: &[TimelineItem]) -> Self {
        let events = Self::default();
        let mut run: Vec<ItemId> = Vec::new();
        let mut last = None;
        // Oldest first, so the ids grow with time.
        for item in library.iter().rev().filter(|item| item.dated) {
            if last.is_some_and(|last: i64| item.captured_at.0 - last > EVENT_GAP_SECONDS) {
                events.add_demo_event(std::mem::take(&mut run));
            }
            last = Some(item.captured_at.0);
            run.push(item.id);
        }
        if !run.is_empty() {
            events.add_demo_event(run);
        }
        events
    }

    fn add_demo_event(&self, items: Vec<ItemId>) {
        let count = self.events.borrow().len();
        let name = count
            .is_multiple_of(5)
            .then(|| DEMO_NAMES[count / 5 % DEMO_NAMES.len()]);
        self.create(name, items);
    }

    /// A new event named `name`, holding `items`, without a key item.
    pub fn create(&self, name: Option<&str>, items: Vec<ItemId>) -> EventId {
        let mut events = self.events.borrow_mut();
        let id = EventId(events.len() as u64 + 1);
        events.push(MemoryEvent {
            id,
            name: name.map(str::to_owned),
            key: None,
            items,
        });
        id
    }

    /// Every event with an item of `library` shown, out of `trash` and not
    /// hidden, the newest first by its earliest such item.
    pub fn events(&self, library: &[TimelineItem], trash: &MemoryTrash) -> Vec<Event> {
        let shown = shown(library, trash);
        let mut listed: Vec<Event> = self
            .events
            .borrow()
            .iter()
            .filter_map(|event| {
                let items: Vec<&TimelineItem> = event
                    .items
                    .iter()
                    .filter_map(|id| shown.get(id).copied())
                    .collect();
                let earliest = items
                    .iter()
                    .min_by_key(|item| (item.captured_at, item.id))?;
                let videos = items
                    .iter()
                    .filter(|item| matches!(item.kind, MediaKind::Video { .. }))
                    .count() as u32;
                Some(Event {
                    id: event.id,
                    name: event.name.clone(),
                    key: event.key,
                    cover: event
                        .key
                        .filter(|key| items.iter().any(|item| item.id == *key))
                        .unwrap_or(earliest.id),
                    photos: items.len() as u32 - videos,
                    videos,
                    start: earliest.captured_at,
                })
            })
            .collect();
        listed.sort_by_key(|event| std::cmp::Reverse((event.start, event.id)));
        listed
    }

    /// The items of `event` shown, in the order of `library`.
    pub fn items(
        &self,
        event: EventId,
        library: &[TimelineItem],
        trash: &MemoryTrash,
    ) -> Vec<ItemId> {
        let events = self.events.borrow();
        let Some(event) = events.iter().find(|known| known.id == event) else {
            return Vec::new();
        };
        let members: HashSet<ItemId> = event.items.iter().copied().collect();
        let trashed: HashSet<ItemId> = trash.items(library).iter().map(|item| item.id).collect();
        library
            .iter()
            .filter(|item| members.contains(&item.id))
            .filter(|item| !item.hidden && !trashed.contains(&item.id))
            .map(|item| item.id)
            .collect()
    }

    /// The items of the events whose name holds `word`, in lower case.
    pub fn items_named(&self, word: &str) -> Vec<ItemId> {
        self.events
            .borrow()
            .iter()
            .filter(|event| {
                event
                    .name
                    .as_ref()
                    .is_some_and(|name| name.to_lowercase().contains(word))
            })
            .flat_map(|event| event.items.iter().copied())
            .collect()
    }

    /// Applies `change`, a rename or a new key; changes no item.
    pub fn change(&self, change: LibraryChange) -> Result<Vec<ItemId>, String> {
        let id = match &change {
            LibraryChange::RenameEvent { event, .. } | LibraryChange::SetEventKey { event, .. } => {
                *event
            }
            _ => return Ok(Vec::new()),
        };
        let mut events = self.events.borrow_mut();
        let event = events
            .iter_mut()
            .find(|known| known.id == id)
            .ok_or_else(|| "The event no longer exists.".to_owned())?;
        match change {
            LibraryChange::RenameEvent { name, .. } => event.name = name,
            LibraryChange::SetEventKey { item, .. } => event.key = item,
            _ => {}
        }
        Ok(Vec::new())
    }
}

/// The items of `library` the timeline shows, out of `trash` and not
/// hidden, by id.
fn shown<'a>(
    library: &'a [TimelineItem],
    trash: &MemoryTrash,
) -> HashMap<ItemId, &'a TimelineItem> {
    let trashed: HashSet<ItemId> = trash.items(library).iter().map(|item| item.id).collect();
    library
        .iter()
        .filter(|item| !item.hidden && !trashed.contains(&item.id))
        .map(|item| (item.id, item))
        .collect()
}
