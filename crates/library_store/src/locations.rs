// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Setting by hand where a set of items were taken: old prints scanned
//! years later, and pictures from cameras without GPS, carry no position.
//!
//! Every item of the set gets the same position, a town's from the place
//! index or another item's, marked as set in Glister ([`EditedFacts`]):
//! reading its file never replaces it, and its sidecar mirrors it
//! (`crate::sidecars`). Its place is then named as any located item's is
//! (`crate::places`): the trigger on a changed position asks for it.
//!
//! Each change reports what every item held before and after it
//! ([`LocationChanged::before`], [`LocationChanged::after`]), and
//! [`LibraryStore::restore_locations`] puts either back exactly, an item
//! without a position included: that is how a change is undone and redone.

use std::collections::HashMap;

use glister_domain::{GeoPoint, MediaItemId};
use rusqlite::params;

use crate::{
    EditedFacts, LibraryStore, StoreResult,
    codec::{id_from_db, location_from_db},
    items::id_array,
    places::label,
};

/// An item whose position was set, with what it held before: enough to
/// restore it exactly.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LocationChanged {
    pub id: MediaItemId,
    pub location: GeoPoint,
    /// `None`: the item had no position.
    pub previous: Option<GeoPoint>,
    pub previous_edited: EditedFacts,
}

impl LocationChanged {
    /// The item as it was before the change.
    pub fn before(&self) -> LocationState {
        LocationState {
            id: self.id,
            location: self.previous,
            edited: self.previous_edited,
        }
    }

    /// The item as the change left it.
    pub fn after(&self) -> LocationState {
        LocationState {
            id: self.id,
            location: Some(self.location),
            edited: self.previous_edited.union(EditedFacts::LOCATION),
        }
    }
}

/// An item's position and whether the user set it: what undoing or
/// redoing a change of position puts back.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LocationState {
    pub id: MediaItemId,
    /// `None`: no position.
    pub location: Option<GeoPoint>,
    /// Only [`EditedFacts::LOCATION`] counts.
    pub edited: EditedFacts,
}

/// Where a set of items were taken, as far as the library knows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Locations {
    /// The items without a position.
    pub unlocated: Vec<MediaItemId>,
    /// How many items have one.
    pub located: usize,
    /// The named places of those, each as "Place, Region, Country" with
    /// the position of the first of its items: the place most of them
    /// were taken in first, then by name.
    pub places: Vec<(String, GeoPoint)>,
}

impl LibraryStore {
    /// Gives the items `ids` the position `location`, in one transaction,
    /// and marks it edited: reading the file never replaces it, and the
    /// items' sidecars mirror all their edited values from then on
    /// (`crate::sidecars`). Ids of items that no longer exist are skipped.
    /// Returns each item written, in no particular order.
    pub fn set_locations(
        &mut self,
        ids: &[MediaItemId],
        location: GeoPoint,
    ) -> StoreResult<Vec<LocationChanged>> {
        let ids = id_array(ids);
        let transaction = self.connection.transaction()?;
        let mut previous = HashMap::new();
        {
            let mut before = transaction.prepare_cached(
                "SELECT id, latitude, longitude, edited FROM media_items WHERE id IN rarray(?1)",
            )?;
            let mut rows = before.query([ids.clone()])?;
            while let Some(row) = rows.next()? {
                let id = id_from_db(row, 0, MediaItemId::new)?;
                let edited = EditedFacts::from_bits(row.get(3)?);
                previous.insert(id, (location_from_db(row, 1)?, edited));
            }
        }
        let changed = {
            let mut update = transaction.prepare_cached(
                "UPDATE media_items SET latitude = ?2, longitude = ?3, edited = edited | ?4, \
                    sidecar_mirror = 1 \
                 WHERE id IN rarray(?1) RETURNING id",
            )?;
            update
                .query_map(
                    params![
                        ids,
                        location.latitude,
                        location.longitude,
                        EditedFacts::LOCATION.bits()
                    ],
                    |row| {
                        let id = id_from_db(row, 0, MediaItemId::new)?;
                        let (previous, previous_edited) = previous[&id];
                        Ok(LocationChanged {
                            id,
                            location,
                            previous,
                            previous_edited,
                        })
                    },
                )?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        transaction.commit()?;
        Ok(changed)
    }

    /// Gives each item of `states` that still exists exactly that
    /// position, or none, and that location mark; its other marks stay,
    /// and its sidecar mirrors all its edited values from then on. Ids of
    /// items that no longer exist are skipped: nothing is recreated. One
    /// transaction. Returns each item restored, in no particular order.
    pub fn restore_locations(&mut self, states: &[LocationState]) -> StoreResult<Vec<MediaItemId>> {
        let transaction = self.connection.transaction()?;
        let mut restored = Vec::with_capacity(states.len());
        {
            // A statement per item: a position bound as a number is put
            // back to the last bit, which its text might not be.
            let mut update = transaction.prepare_cached(
                "UPDATE media_items SET latitude = ?2, longitude = ?3, \
                    edited = (edited & ~?5) | (?4 & ?5), sidecar_mirror = 1 \
                 WHERE id = ?1",
            )?;
            for state in states {
                let written = update.execute(params![
                    state.id.get(),
                    state.location.map(|location| location.latitude),
                    state.location.map(|location| location.longitude),
                    state.edited.bits(),
                    EditedFacts::LOCATION.bits(),
                ])?;
                if written > 0 {
                    restored.push(state.id);
                }
            }
        }
        transaction.commit()?;
        Ok(restored)
    }

    /// Where the items `ids` were taken, in one query: those without a
    /// position, and the named places of the others.
    pub fn locations(&self, ids: &[MediaItemId]) -> StoreResult<Locations> {
        let mut statement = self.connection.prepare_cached(
            "SELECT m.id, m.latitude, m.longitude, p.name, p.region, p.country \
             FROM media_items AS m LEFT JOIN places AS p ON p.id = m.place_id \
             WHERE m.id IN rarray(?1) ORDER BY m.id",
        )?;
        let mut locations = Locations::default();
        // Each place with how many of the items were taken there.
        let mut places: Vec<(String, GeoPoint, usize)> = Vec::new();
        let mut rows = statement.query([id_array(ids)])?;
        while let Some(row) = rows.next()? {
            let Some(location) = location_from_db(row, 1)? else {
                locations
                    .unlocated
                    .push(id_from_db(row, 0, MediaItemId::new)?);
                continue;
            };
            locations.located += 1;
            let Some(name) = row.get::<_, Option<String>>(3)? else {
                // Not named yet, or nowhere near a place.
                continue;
            };
            let (region, country): (String, String) = (row.get(4)?, row.get(5)?);
            let place = label([&name, &region, &country]);
            match places.iter_mut().find(|(known, _, _)| *known == place) {
                Some((_, _, count)) => *count += 1,
                None => places.push((place, location, 1)),
            }
        }
        places.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.0.cmp(&b.0)));
        locations.places = places
            .into_iter()
            .map(|(place, location, _)| (place, location))
            .collect();
        Ok(locations)
    }
}

#[cfg(test)]
mod tests {
    use glister_domain::RelativePath;

    use super::*;
    use crate::{
        FileFacts, SidecarValues,
        places::tests::{located, places},
    };

    fn point(latitude: f64, longitude: f64) -> GeoPoint {
        GeoPoint::new(latitude, longitude).expect("a position")
    }

    fn location_of(store: &LibraryStore, id: MediaItemId) -> Option<GeoPoint> {
        let item = store.item(id).ok().flatten()?;
        item.facts.location
    }

    /// A library of an item without a position, one in Lyon and another
    /// without, the place index set and the items named.
    fn library() -> (LibraryStore, Vec<MediaItemId>) {
        let mut store = LibraryStore::open_in_memory().expect("store");
        let ids = store
            .insert_items(&[
                located("a.jpg", None),
                located("b.jpg", Some((45.76, 4.84))),
                located("c.jpg", None),
            ])
            .expect("insert");
        store.set_places(places(), "index-1").expect("places");
        store.name_places(10).expect("named");
        (store, ids)
    }

    #[test]
    fn a_place_set_by_hand_is_named_and_undone_to_what_each_item_held() {
        let (mut store, ids) = library();
        let paris = point(48.8566, 2.3522);

        let changed = store.set_locations(&ids, paris).expect("set");

        assert_eq!(changed.len(), 3);
        for id in &ids {
            assert_eq!(location_of(&store, *id), Some(paris));
            assert!(
                store
                    .edited_facts(*id)
                    .expect("marks")
                    .contains(EditedFacts::LOCATION)
            );
        }
        // Named as any located item is, the one moved included.
        assert_eq!(store.name_places(10), Ok(3));
        assert_eq!(
            store.item_place(ids[1]).expect("place").as_deref(),
            Some("Paris, Île-de-France, France")
        );

        // Undone: none again for two, Lyon for the third, unmarked.
        let before: Vec<LocationState> = changed.iter().map(LocationChanged::before).collect();
        let mut restored = store.restore_locations(&before).expect("undone");
        restored.sort();
        assert_eq!(restored, ids);
        assert_eq!(location_of(&store, ids[0]), None);
        assert_eq!(location_of(&store, ids[1]), Some(point(45.76, 4.84)));
        assert_eq!(location_of(&store, ids[2]), None);
        for id in &ids {
            assert_eq!(store.edited_facts(*id), Ok(EditedFacts::empty()));
        }
        assert_eq!(store.name_places(10), Ok(1));
        assert_eq!(
            store.item_place(ids[1]).expect("place").as_deref(),
            Some("Lyon, Auvergne-Rhône-Alpes, France")
        );
        assert_eq!(store.item_place(ids[0]), Ok(None));

        // Redone.
        let after: Vec<LocationState> = changed.iter().map(LocationChanged::after).collect();
        store.restore_locations(&after).expect("redone");
        assert_eq!(location_of(&store, ids[2]), Some(paris));
        assert!(
            store
                .edited_facts(ids[2])
                .expect("marks")
                .contains(EditedFacts::LOCATION)
        );
    }

    #[test]
    fn only_the_items_given_change_and_deleted_ones_are_skipped() {
        let (mut store, ids) = library();
        let paris = point(48.8566, 2.3522);
        let gone = MediaItemId::new(999).expect("id");

        let changed = store.set_locations(&[ids[0], gone], paris).expect("set");

        assert_eq!(changed.len(), 1);
        assert_eq!(changed[0].before().location, None);
        assert_eq!(location_of(&store, ids[1]), Some(point(45.76, 4.84)));
        assert_eq!(location_of(&store, ids[2]), None);
        let states = [
            changed[0].before(),
            LocationState {
                id: gone,
                location: Some(paris),
                edited: EditedFacts::LOCATION,
            },
        ];
        assert_eq!(store.restore_locations(&states), Ok(vec![ids[0]]));
        assert_eq!(store.item(gone), Ok(None));
    }

    #[test]
    fn a_selection_tells_its_items_without_a_position_from_its_places() {
        let (mut store, mut ids) = library();
        ids.extend(
            store
                .insert_items(&[
                    located("d.jpg", Some((48.86, 2.35))),
                    located("e.jpg", Some((48.85, 2.34))),
                    // Mid-Atlantic: located, but no place to offer.
                    located("f.jpg", Some((30.0, -40.0))),
                ])
                .expect("insert"),
        );
        store.name_places(10).expect("named");

        let locations = store.locations(&ids).expect("read");

        assert_eq!(locations.unlocated, [ids[0], ids[2]]);
        assert_eq!(locations.located, 4);
        // Paris, where two were taken, first, at the first one's position.
        assert_eq!(
            locations.places,
            [
                (
                    "Paris, Île-de-France, France".to_owned(),
                    point(48.86, 2.35)
                ),
                (
                    "Lyon, Auvergne-Rhône-Alpes, France".to_owned(),
                    point(45.76, 4.84)
                ),
            ]
        );
        assert_eq!(store.locations(&[]), Ok(Locations::default()));
    }

    #[test]
    fn a_place_set_by_hand_survives_reading_the_file_and_goes_to_the_sidecar() {
        let (mut store, ids) = library();
        let paris = point(48.8566, 2.3522);
        let changed = store.set_locations(&ids[..1], paris).expect("set");

        // The file states no position: the one set stays.
        store
            .record_file_facts(&[(ids[0], FileFacts::default())], &jiff::tz::TimeZone::UTC)
            .expect("read");
        assert_eq!(location_of(&store, ids[0]), Some(paris));

        let due = store.sidecars_due().expect("due");
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].path, RelativePath::new("a.jpg").expect("path"));
        let wanted = SidecarValues {
            location: Some(paris),
            ..SidecarValues::default()
        };
        assert_eq!(due[0].wanted, wanted);
        assert_eq!(due[0].written, SidecarValues::default());
        store
            .record_sidecars(&[(ids[0], wanted.clone())])
            .expect("recorded");
        assert_eq!(store.sidecars_due(), Ok(Vec::new()));

        // Undone: the sidecar is due to lose it.
        store
            .restore_locations(&[changed[0].before()])
            .expect("undone");
        let due = store.sidecars_due().expect("due");
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].wanted, SidecarValues::default());
        assert_eq!(due[0].written, wanted);
    }

    #[test]
    fn a_place_a_sidecar_states_comes_back_into_a_library_that_lost_it() {
        let mut store = LibraryStore::open_in_memory().expect("store");
        let ids = store
            .insert_items(&[
                located("a.jpg", None),
                located("b.jpg", Some((45.76, 4.84))),
                located("c.jpg", None),
            ])
            .expect("insert");
        let paris = point(48.8566, 2.3522);
        let lyon = point(45.76, 4.84);
        let from_sidecar = |file: Option<GeoPoint>| FileFacts {
            capture: Some(glister_domain::CaptureFacts {
                location: file,
                ..glister_domain::CaptureFacts::default()
            }),
            sidecar_location: Some(paris),
            ..FileFacts::default()
        };
        // Set by hand before: the sidecar's stays out.
        store.set_locations(&ids[2..], lyon).expect("set");

        store
            .record_file_facts(
                &[
                    (ids[0], from_sidecar(None)),
                    (ids[1], from_sidecar(Some(lyon))),
                    (ids[2], from_sidecar(None)),
                ],
                &jiff::tz::TimeZone::UTC,
            )
            .expect("read");

        // The file states none, or another: the sidecar's is the user's.
        for id in &ids[..2] {
            assert_eq!(location_of(&store, *id), Some(paris));
            assert!(
                store
                    .edited_facts(*id)
                    .expect("marks")
                    .contains(EditedFacts::LOCATION)
            );
        }
        assert_eq!(location_of(&store, ids[2]), Some(lyon));
        // The file's own position, repeated in its sidecar, is no edit.
        let same = FileFacts {
            sidecar_location: Some(lyon),
            ..from_sidecar(Some(lyon))
        };
        let more = store
            .insert_items(&[located("d.jpg", None)])
            .expect("insert");
        store
            .record_file_facts(&[(more[0], same)], &jiff::tz::TimeZone::UTC)
            .expect("read");
        assert_eq!(location_of(&store, more[0]), Some(lyon));
        assert_eq!(store.edited_facts(more[0]), Ok(EditedFacts::empty()));
    }
}
