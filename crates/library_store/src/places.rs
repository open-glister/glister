// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Place names: the place nearest to each located item, with its region
//! and its country, looked up in the place index (`glister-places`).
//!
//! Each item keeps a key into the `places` table, which holds each place's
//! names once: search matches the few places' names, as it does events',
//! then the items by key, so a library's worth of lookups never runs as
//! the user types. An item is named once, in the background
//! ([`LibraryStore::name_places`]), after its import or the migration that
//! brought places in. Whatever changes its location clears its key (a
//! trigger), to be named again; another index clears every key
//! ([`LibraryStore::set_places`]).
//!
//! The other way round, [`LibraryStore::find_places`] finds the index's
//! places by name, with their positions, for an item's place set by hand
//! (`crate::locations`).
//!
//! [`LibraryStore::item_labels`] reads what the grid shows over a
//! screenful of thumbnails when asked to: each item's place and its tags.

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use glister_domain::{GeoPoint, MediaItemId};
use glister_places::Places;
use rusqlite::{OptionalExtension, params};

use crate::{LibraryStore, StoreResult, codec::id_from_db, items::id_array, search::fold};

/// What the grid shows over an item's thumbnail when asked to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ItemLabels {
    pub id: MediaItemId,
    /// The place it was taken in, by its own name alone ("Paris"), if it
    /// has been named and a place is near enough.
    pub place: Option<String>,
    /// The names of the tags it carries, by name.
    pub tags: Vec<String>,
}

/// The key of an item that no place is near enough to.
const NO_PLACE: i64 = 0;

/// A place's names as the user reads them: "Paris, Île-de-France,
/// France", without a part that is unknown or repeats the one before it
/// ("Singapore, Singapore").
pub(crate) fn label(names: [&str; 3]) -> String {
    let mut parts: Vec<&str> = Vec::with_capacity(3);
    for part in names.into_iter().filter(|part| !part.is_empty()) {
        if parts.last() != Some(&part) {
            parts.push(part);
        }
    }
    parts.join(", ")
}

impl LibraryStore {
    /// Names the items' places from `places`, the index whose file's
    /// SHA-256 is `index`. When the places stored came from another index,
    /// they are cleared, to be named again from this one.
    pub fn set_places(&mut self, places: Arc<Places>, index: &str) -> StoreResult<()> {
        let transaction = self.connection.transaction()?;
        let same: bool = transaction.query_row(
            "SELECT place_index IS ?1 FROM preferences",
            [index],
            |row| row.get(0),
        )?;
        if !same {
            transaction.execute_batch(
                "UPDATE media_items SET place_id = NULL WHERE place_id IS NOT NULL; \
                 DELETE FROM places;",
            )?;
            transaction.execute("UPDATE preferences SET place_index = ?1", [index])?;
        }
        transaction.commit()?;
        self.places = Some(places);
        Ok(())
    }

    /// Names the places of up to `limit` located items not named yet, in
    /// one transaction. Returns how many it named: fewer than `limit` when
    /// none is left, and none without an index ([`Self::set_places`]).
    /// That last call also forgets the places no item is named after any
    /// more.
    pub fn name_places(&mut self, limit: usize) -> StoreResult<usize> {
        let Some(places) = self.places.clone() else {
            return Ok(0);
        };
        let transaction = self.connection.transaction()?;
        let unnamed: Vec<(i64, f64, f64)> = transaction
            .prepare_cached(
                "SELECT id, latitude, longitude FROM media_items \
                 INDEXED BY media_items_unnamed_place \
                 WHERE place_id IS NULL AND latitude IS NOT NULL ORDER BY id LIMIT ?1",
            )?
            .query_map([i64::try_from(limit).unwrap_or(i64::MAX)], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })?
            .collect::<rusqlite::Result<_>>()?;
        {
            let mut insert = transaction.prepare_cached(
                "INSERT INTO places (name, region, country, folded) VALUES (?1, ?2, ?3, ?4) \
                 ON CONFLICT DO UPDATE SET name = excluded.name RETURNING id",
            )?;
            let mut name =
                transaction.prepare_cached("UPDATE media_items SET place_id = ?2 WHERE id = ?1")?;
            // Nearby items share their place: each is written once.
            let mut keys: HashMap<[&str; 3], i64> = HashMap::new();
            for (id, latitude, longitude) in &unnamed {
                let key = match places.nearest(*latitude, *longitude) {
                    Some(place) => {
                        let names = [place.name, place.region.unwrap_or_default(), place.country];
                        match keys.get(&names) {
                            Some(key) => *key,
                            None => {
                                let folded = fold(&names.join("\n"));
                                let key = insert.query_row(
                                    params![names[0], names[1], names[2], folded],
                                    |row| row.get(0),
                                )?;
                                keys.insert(names, key);
                                key
                            }
                        }
                    }
                    None => NO_PLACE,
                };
                name.execute(params![id, key])?;
            }
        }
        if unnamed.len() < limit {
            transaction.execute(
                "DELETE FROM places WHERE id NOT IN \
                 (SELECT place_id FROM media_items WHERE place_id IS NOT NULL)",
                [],
            )?;
        }
        transaction.commit()?;
        Ok(unnamed.len())
    }

    /// Up to `limit` places of the index whose name starts with `text`,
    /// whatever its case and accents, each as "Place, Region, Country"
    /// with its position: those the library's items are already named
    /// after first, then the others; each group by name, places of one
    /// name by population, largest first
    /// (`glister_places::Places::named`). `None` without an index
    /// ([`Self::set_places`]).
    pub fn find_places(
        &self,
        text: &str,
        limit: usize,
    ) -> StoreResult<Option<Vec<(String, GeoPoint)>>> {
        let Some(places) = &self.places else {
            return Ok(None);
        };
        // Each as its three names on three lines.
        let used: HashSet<String> = self
            .connection
            .prepare_cached("SELECT name || char(10) || region || char(10) || country FROM places")?
            .query_map([], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        let (mut found, mut others) = (Vec::new(), Vec::new());
        let mut key = String::new();
        for place in places.named(text) {
            let names = [place.name, place.region.unwrap_or_default(), place.country];
            let Some(position) = GeoPoint::new(place.latitude, place.longitude) else {
                continue;
            };
            key.clear();
            key.push_str(&names.join("\n"));
            if used.contains(&key) {
                found.push((label(names), position));
            } else if others.len() < limit {
                others.push((label(names), position));
            }
        }
        found.extend(others);
        found.truncate(limit);
        Ok(Some(found))
    }

    /// The place of `item`, as "Place, Region, Country", if it has been
    /// named and a place is near enough.
    pub fn item_place(&self, item: MediaItemId) -> StoreResult<Option<String>> {
        let names: Option<[String; 3]> = self
            .connection
            .prepare_cached(
                "SELECT p.name, p.region, p.country FROM media_items AS m \
                 JOIN places AS p ON p.id = m.place_id WHERE m.id = ?1",
            )?
            .query_row([item.get()], |row| {
                Ok([row.get(0)?, row.get(1)?, row.get(2)?])
            })
            .optional()?;
        Ok(names.map(|[name, region, country]| label([&name, &region, &country])))
    }

    /// The place and the tags of `items`, by item, in one query sized for
    /// a screenful of the grid. An item with neither is left out.
    pub fn item_labels(&self, items: &[MediaItemId]) -> StoreResult<Vec<ItemLabels>> {
        let mut statement = self.connection.prepare_cached(
            "SELECT m.id, p.name, t.name FROM media_items AS m \
             LEFT JOIN places AS p ON p.id = m.place_id \
             LEFT JOIN item_tags AS it ON it.item_id = m.id \
             LEFT JOIN tags AS t ON t.id = it.tag_id \
             WHERE m.id IN rarray(?1) AND (p.id IS NOT NULL OR t.id IS NOT NULL) \
             ORDER BY m.id, t.name COLLATE NOCASE, t.id",
        )?;
        let mut rows = statement.query([id_array(items)])?;
        let mut labels: Vec<ItemLabels> = Vec::new();
        while let Some(row) = rows.next()? {
            let id = id_from_db(row, 0, MediaItemId::new)?;
            if labels.last().is_none_or(|last| last.id != id) {
                labels.push(ItemLabels {
                    id,
                    place: row.get(1)?,
                    tags: Vec::new(),
                });
            }
            if let (Some(item), Some(tag)) = (labels.last_mut(), row.get(2)?) {
                item.tags.push(tag);
            }
        }
        Ok(labels)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use glister_domain::{CaptureFacts, GeoPoint, MediaItem, MediaKind, Orientation, RelativePath};
    use glister_places::{Entry, build_index};

    use super::*;

    /// A small index: Paris and Lyon in France, Reykjavík in Iceland, and
    /// a place whose region is unknown.
    pub(crate) fn places() -> Arc<Places> {
        let entry = |latitude, longitude, name: &str, region: Option<&str>, country: &str| Entry {
            latitude,
            longitude,
            name: name.to_owned(),
            region: region.map(str::to_owned),
            country: country.to_owned(),
            population: 5_000,
        };
        Arc::new(
            Places::from_bytes(&build_index(&[
                entry(48.8566, 2.3522, "Paris", Some("Île-de-France"), "France"),
                entry(
                    45.764,
                    4.8357,
                    "Lyon",
                    Some("Auvergne-Rhône-Alpes"),
                    "France",
                ),
                entry(
                    64.1355,
                    -21.8954,
                    "Reykjavík",
                    Some("Capital Region"),
                    "Iceland",
                ),
                entry(1.29, 103.85, "Singapore", None, "Singapore"),
            ]))
            .expect("a built index parses"),
        )
    }

    pub(crate) fn located(path: &str, location: Option<(f64, f64)>) -> MediaItem {
        MediaItem {
            kind: MediaKind::Photo,
            path: RelativePath::new(path).expect("relative path"),
            file_size: 1_000,
            mime_type: "image/jpeg".to_owned(),
            captured: None,
            imported_at_unix: 1_700_000_000,
            import_batch: 1_700_000_000,
            pixel_size: None,
            orientation: Orientation::Normal,
            video_duration: None,
            favourite: false,
            hidden: false,
            trashed_at_unix: None,
            title: None,
            comment: None,
            event: None,
            facts: CaptureFacts {
                location: location
                    .and_then(|(latitude, longitude)| GeoPoint::new(latitude, longitude)),
                ..CaptureFacts::default()
            },
        }
    }

    fn label_of(store: &LibraryStore, item: MediaItemId) -> Option<String> {
        store.item_place(item).expect("the place")
    }

    #[test]
    fn located_items_are_named_in_batches_and_others_never() {
        let mut store = LibraryStore::open_in_memory().expect("store");
        let ids = store
            .insert_items(&[
                located("a.jpg", Some((48.86, 2.35))),
                located("b.jpg", Some((45.76, 4.84))),
                located("c.jpg", None),
                // Mid-Atlantic: no place within reach.
                located("d.jpg", Some((30.0, -40.0))),
                located("e.jpg", Some((1.3, 103.86))),
            ])
            .expect("insert");
        assert_eq!(store.name_places(10), Ok(0), "no index: nothing named");
        assert_eq!(label_of(&store, ids[0]), None);

        store.set_places(places(), "index-1").expect("places");
        assert_eq!(store.name_places(3), Ok(3));
        assert_eq!(store.name_places(3), Ok(1), "the last one");
        assert_eq!(store.name_places(3), Ok(0), "all named");
        assert_eq!(
            label_of(&store, ids[0]).as_deref(),
            Some("Paris, Île-de-France, France")
        );
        assert_eq!(
            label_of(&store, ids[1]).as_deref(),
            Some("Lyon, Auvergne-Rhône-Alpes, France")
        );
        assert_eq!(label_of(&store, ids[2]), None, "no location");
        assert_eq!(label_of(&store, ids[3]), None, "nothing near");
        assert_eq!(label_of(&store, ids[4]).as_deref(), Some("Singapore"));
    }

    #[test]
    fn a_screenful_of_items_reads_its_places_and_tags_at_once() {
        let mut store = LibraryStore::open_in_memory().expect("store");
        let ids = store
            .insert_items(&[
                located("a.jpg", Some((48.86, 2.35))),
                located("b.jpg", None),
                located("c.jpg", None),
                // Mid-Atlantic: no place within reach.
                located("d.jpg", Some((30.0, -40.0))),
                located("e.jpg", Some((45.76, 4.84))),
            ])
            .expect("insert");
        store.set_places(places(), "index-1").expect("places");
        store.name_places(10).expect("named");
        let tag = |name: &str| glister_domain::Tag {
            name: name.to_owned(),
            parent: None,
        };
        store.create_tag(&tag("sea"), &ids[..2]).expect("tag");
        store.create_tag(&tag("Boats"), &ids[..1]).expect("tag");

        let labels = |id, place: Option<&str>, tags: &[&str]| ItemLabels {
            id,
            place: place.map(str::to_owned),
            tags: tags.iter().map(|tag| (*tag).to_owned()).collect(),
        };
        // Asked in any order; the last is not asked for.
        assert_eq!(
            store.item_labels(&[ids[3], ids[2], ids[1], ids[0]]),
            Ok(vec![
                labels(ids[0], Some("Paris"), &["Boats", "sea"]),
                labels(ids[1], None, &["sea"]),
            ])
        );
        assert_eq!(store.item_labels(&[]), Ok(Vec::new()));
    }

    #[test]
    fn places_are_found_by_name_those_the_library_uses_first() {
        let mut store = LibraryStore::open_in_memory().expect("store");
        assert_eq!(store.find_places("par", 10), Ok(None), "no index");
        let entry =
            |latitude, longitude, name: &str, region: &str, country: &str, population| Entry {
                latitude,
                longitude,
                name: name.to_owned(),
                region: Some(region.to_owned()),
                country: country.to_owned(),
                population,
            };
        let index = Places::from_bytes(&build_index(&[
            entry(43.2, -80.38, "Paris", "Ontario", "Canada", 12_000),
            entry(48.86, 2.35, "Paris", "Île-de-France", "France", 2_100_000),
            entry(33.66, -95.55, "Paris", "Texas", "United States", 25_000),
            entry(44.63, 5.1, "Parisot", "Occitanie", "France", 5_000),
        ]))
        .expect("a built index parses");
        store
            .set_places(Arc::new(index), "index-1")
            .expect("places");
        let labels = |store: &LibraryStore, text: &str, limit: usize| -> Vec<String> {
            store
                .find_places(text, limit)
                .expect("search")
                .expect("an index")
                .into_iter()
                .map(|(label, _)| label)
                .collect()
        };

        // By name, places of one name by population, largest first.
        assert_eq!(
            labels(&store, "pari", 10),
            [
                "Paris, Île-de-France, France",
                "Paris, Texas, United States",
                "Paris, Ontario, Canada",
                "Parisot, Occitanie, France",
            ]
        );
        assert_eq!(labels(&store, "", 10), [] as [&str; 0]);
        // Cut after that order: the smallest are left out.
        assert_eq!(
            labels(&store, "pari", 2),
            [
                "Paris, Île-de-France, France",
                "Paris, Texas, United States"
            ]
        );

        // A place an item is named after comes first, even past the limit,
        // then the others by population.
        store
            .insert_items(&[located("a.jpg", Some((43.2, -80.38)))])
            .expect("insert");
        store.name_places(10).expect("named");
        assert_eq!(
            labels(&store, "PARÍ", 2),
            ["Paris, Ontario, Canada", "Paris, Île-de-France, France"]
        );
        let found = store.find_places("paris, t", 10).expect("search");
        assert_eq!(found, Some(Vec::new()), "the name alone is matched");
        let (_, position) = store
            .find_places("parisot", 1)
            .expect("search")
            .expect("an index")
            .remove(0);
        assert!(
            (position.latitude - 44.63).abs() < 1e-5 && (position.longitude - 5.1).abs() < 1e-5
        );
    }

    #[test]
    fn a_moved_item_is_named_again_and_another_index_renames_all() {
        let mut store = LibraryStore::open_in_memory().expect("store");
        let ids = store
            .insert_items(&[
                located("a.jpg", Some((48.86, 2.35))),
                located("b.jpg", Some((45.76, 4.84))),
            ])
            .expect("insert");
        store.set_places(places(), "index-1").expect("places");
        assert_eq!(store.name_places(10), Ok(2));

        // Rewriting the same location keeps the name; a new one clears it.
        let set = |store: &LibraryStore, id: MediaItemId, latitude: f64, longitude: f64| {
            store
                .connection
                .execute(
                    "UPDATE media_items SET latitude = ?2, longitude = ?3 WHERE id = ?1",
                    params![id.get(), latitude, longitude],
                )
                .expect("moved");
        };
        set(&store, ids[0], 48.86, 2.35);
        assert_eq!(store.name_places(10), Ok(0));
        set(&store, ids[0], 64.14, -21.9);
        assert_eq!(label_of(&store, ids[0]), None, "not named yet");
        assert_eq!(store.name_places(10), Ok(1));
        assert_eq!(
            label_of(&store, ids[0]).as_deref(),
            Some("Reykjavík, Capital Region, Iceland")
        );

        // The same index again keeps the names; another clears them all.
        store.set_places(places(), "index-1").expect("places");
        assert_eq!(store.name_places(10), Ok(0));
        store.set_places(places(), "index-2").expect("places");
        assert_eq!(label_of(&store, ids[1]), None);
        assert_eq!(store.name_places(10), Ok(2));
        assert_eq!(
            label_of(&store, ids[1]).as_deref(),
            Some("Lyon, Auvergne-Rhône-Alpes, France")
        );
    }

    #[test]
    fn labels_leave_out_unknown_and_repeated_parts() {
        assert_eq!(
            label(["Paris", "Île-de-France", "France"]),
            "Paris, Île-de-France, France"
        );
        assert_eq!(label(["Nowhere", "", "Iceland"]), "Nowhere, Iceland");
        assert_eq!(label(["Singapore", "", "Singapore"]), "Singapore");
    }

    #[test]
    fn places_no_item_is_named_after_are_forgotten() {
        let mut store = LibraryStore::open_in_memory().expect("store");
        let ids = store
            .insert_items(&[
                located("a.jpg", Some((48.86, 2.35))),
                located("b.jpg", Some((48.85, 2.36))),
                located("c.jpg", Some((45.76, 4.84))),
            ])
            .expect("insert");
        store.set_places(places(), "index").expect("places");
        assert_eq!(store.name_places(10), Ok(3));
        let count = |store: &LibraryStore| -> i64 {
            store
                .connection
                .query_row("SELECT COUNT(*) FROM places", [], |row| row.get(0))
                .expect("count")
        };
        assert_eq!(count(&store), 2, "Paris once, and Lyon");

        store
            .connection
            .execute(
                "UPDATE media_items SET latitude = 48.86, longitude = 2.35 WHERE id = ?1",
                [ids[2].get()],
            )
            .expect("moved to Paris");
        assert_eq!(store.name_places(10), Ok(1));
        assert_eq!(count(&store), 1, "Lyon is forgotten");
    }
}
