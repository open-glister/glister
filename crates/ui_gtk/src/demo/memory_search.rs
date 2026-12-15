// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Search over the memory library of the demo and the tests, by the
//! library's rules as far as its items have the facts: every word must
//! match, ignoring case, the item's camera, its kind ("photo", "video"),
//! the path of one of its tags, the name of one of its albums or of its
//! event, or, for a date (2019, 2019-07, 2019-07-14), its capture date.
//! The Trash is left out. Its names are plain ASCII: accents are not folded. "On this day",
//! "Show pictures nearby" and the map's located items follow the library's rules too.

use std::collections::HashSet;

use super::{MemoryAlbums, MemoryEvents, MemoryTags, MemoryTrash, camera_for};
use crate::source::{ItemId, LocalDateTime, Located, MediaKind, Position, TimelineItem};

/// The items of `library` out of `trash` that match `query`.
pub(crate) fn search(
    library: &[TimelineItem],
    events: &MemoryEvents,
    albums: &MemoryAlbums,
    tags: &MemoryTags,
    trash: &MemoryTrash,
    query: &str,
) -> Vec<ItemId> {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    if words.is_empty() {
        return Vec::new();
    }
    let paths = tags.lowercase_paths();
    let listed = albums.albums();
    // Per word, the items one of their tags, albums or events gives it.
    let named: Vec<HashSet<ItemId>> = words
        .iter()
        .map(|word| {
            let tagged = paths
                .iter()
                .filter(|(_, path)| path.contains(word.as_str()))
                .flat_map(|(tag, _)| tags.items(*tag));
            let in_albums = listed
                .iter()
                .filter(|album| album.name.to_lowercase().contains(word.as_str()))
                .flat_map(|album| albums.items(album.id));
            tagged
                .chain(in_albums)
                .chain(events.items_named(word))
                .collect()
        })
        .collect();
    let trashed: HashSet<ItemId> = trash.items(library).iter().map(|item| item.id).collect();
    library
        .iter()
        .filter(|item| !trashed.contains(&item.id))
        .filter(|item| {
            let civil = item.captured_at.civil();
            let date = format!("{:04}-{:02}-{:02}", civil.year, civil.month, civil.day);
            let camera = camera_for(civil.year).0.to_lowercase();
            let kind = match item.kind {
                MediaKind::Photo => "photo",
                MediaKind::Video { .. } => "video",
            };
            words.iter().zip(&named).all(|(word, named)| {
                let is_date = matches!(word.len(), 4 | 7 | 10)
                    && word
                        .bytes()
                        .all(|byte| byte.is_ascii_digit() || byte == b'-');
                named.contains(&item.id)
                    || camera.contains(word.as_str())
                    || kind.contains(word.as_str())
                    || (is_date && item.dated && date.starts_with(word.as_str()))
            })
        })
        .map(|item| item.id)
        .collect()
}

/// The items of `library` out of `trash` captured on the month and day of
/// `today` in an earlier year, by the library's rule: on 28 February of a
/// year without a 29th, those of 29 February come too.
pub(crate) fn on_this_day(
    library: &[TimelineItem],
    trash: &MemoryTrash,
    today: LocalDateTime,
) -> Vec<ItemId> {
    let today = today.civil();
    let leap = today.year % 4 == 0 && (today.year % 100 != 0 || today.year % 400 == 0);
    let leap_day_too = (today.month, today.day) == (2, 28) && !leap;
    let trashed: HashSet<ItemId> = trash.items(library).iter().map(|item| item.id).collect();
    library
        .iter()
        .filter(|item| item.dated && !trashed.contains(&item.id))
        .filter(|item| {
            let captured = item.captured_at.civil();
            let day = (captured.month, captured.day);
            captured.year < today.year
                && (day == (today.month, today.day) || (leap_day_too && day == (2, 29)))
        })
        .map(|item| item.id)
        .collect()
}

/// The items of `library` out of `trash` taken within `metres` of where
/// `item` was taken, by the library's rule; `position` says where each
/// item was taken. Nothing if `item` has none.
pub(crate) fn nearby(
    library: &[TimelineItem],
    trash: &MemoryTrash,
    item: ItemId,
    metres: u32,
    position: impl Fn(ItemId) -> Option<Position>,
) -> Vec<ItemId> {
    let Some(centre) = position(item) else {
        return Vec::new();
    };
    let km = f64::from(metres) / 1000.0;
    let trashed: HashSet<ItemId> = trash.items(library).iter().map(|item| item.id).collect();
    library
        .iter()
        .filter(|item| !trashed.contains(&item.id))
        .filter(|item| {
            position(item.id).is_some_and(|at| {
                glister_places::distance_km(
                    (centre.latitude, centre.longitude),
                    (at.latitude, at.longitude),
                ) <= km
            })
        })
        .map(|item| item.id)
        .collect()
}

/// The items of `library` out of `trash` that have a position, with it,
/// hidden ones included; `position` says where each item was taken.
pub(crate) fn located(
    library: &[TimelineItem],
    trash: &MemoryTrash,
    position: impl Fn(ItemId) -> Option<Position>,
) -> Vec<Located> {
    let trashed: HashSet<ItemId> = trash.items(library).iter().map(|item| item.id).collect();
    library
        .iter()
        .filter(|item| !trashed.contains(&item.id))
        .filter_map(|item| {
            position(item.id).map(|position| Located {
                id: item.id,
                position,
            })
        })
        .collect()
}
