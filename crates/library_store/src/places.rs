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

use std::{collections::HashMap, sync::Arc};

use glister_domain::MediaItemId;
use glister_places::Places;
use rusqlite::{OptionalExtension, params};

use crate::{LibraryStore, StoreResult, search::fold};

/// The key of an item that no place is near enough to.
const NO_PLACE: i64 = 0;

/// A place's names as the user reads them: "Paris, Île-de-France,
/// France", without a part that is unknown or repeats the one before it
/// ("Singapore, Singapore").
fn label(names: [&str; 3]) -> String {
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
