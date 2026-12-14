// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

use glister_domain::{
    CaptureFacts, GeoPoint, MediaItem, MediaItemId, MediaKind, Orientation, PixelSize, RelativePath,
};

use super::*;

/// Kilometres per degree of latitude, on the mean sphere.
const KM_PER_DEGREE: f64 = EARTH_RADIUS_KM * std::f64::consts::PI / 180.0;

/// A photo taken at `position`, if it has one.
fn photo(index: usize, position: Option<(f64, f64)>) -> MediaItem {
    MediaItem {
        kind: MediaKind::Photo,
        path: RelativePath::new(format!("{index}.jpg")).expect("relative path"),
        file_size: 100,
        mime_type: "image/jpeg".to_owned(),
        captured: None,
        imported_at_unix: 0,
        import_batch: 0,
        pixel_size: PixelSize::new(4000, 3000),
        orientation: Orientation::Normal,
        video_duration: None,
        favourite: false,
        hidden: false,
        trashed_at_unix: None,
        title: None,
        comment: None,
        event: None,
        facts: CaptureFacts {
            location: position.and_then(|(latitude, longitude)| GeoPoint::new(latitude, longitude)),
            ..CaptureFacts::default()
        },
    }
}

/// A library of a photo per position, `None` for one without.
fn library(positions: &[Option<(f64, f64)>]) -> (LibraryStore, Vec<MediaItemId>) {
    let mut store = LibraryStore::open_in_memory().expect("store");
    let items: Vec<MediaItem> = positions
        .iter()
        .enumerate()
        .map(|(index, position)| photo(index, *position))
        .collect();
    let ids = store.insert_items(&items).expect("insert");
    (store, ids)
}

/// What `store` finds within `km` of `item`, sorted.
fn near(store: &LibraryStore, item: MediaItemId, km: f64) -> Vec<MediaItemId> {
    let mut found = store.items_near(item, km).expect("near");
    found.sort();
    found
}

/// The position `km` north and `east_km` east of (`latitude`, `longitude`),
/// for distances small enough to add as on a plane.
fn offset(latitude: f64, longitude: f64, north_km: f64, east_km: f64) -> Option<(f64, f64)> {
    Some((
        latitude + north_km / KM_PER_DEGREE,
        longitude + east_km / (KM_PER_DEGREE * latitude.to_radians().cos()),
    ))
}

#[test]
fn finds_the_items_within_the_distance_the_item_itself_included() {
    let (lat, lon) = (45.76, 4.84);
    let (mut store, ids) = library(&[
        Some((lat, lon)),
        offset(lat, lon, 0.5, 0.0),
        offset(lat, lon, 0.0, -0.9),
        offset(lat, lon, 0.7, 0.7),
        offset(lat, lon, 1.1, 0.0),
        offset(lat, lon, 0.0, 4.0),
        None,
        // Hidden, and in the Trash.
        offset(lat, lon, -0.3, 0.0),
        offset(lat, lon, 0.2, 0.2),
    ]);
    store.set_hidden(&ids[7..8], true).expect("hidden");
    store.move_to_trash(&ids[8..9], 1).expect("trashed");

    assert_eq!(
        near(&store, ids[0], 1.0),
        [ids[0], ids[1], ids[2], ids[3], ids[7]]
    );
    assert_eq!(
        near(&store, ids[0], 5.0),
        [ids[0], ids[1], ids[2], ids[3], ids[4], ids[5], ids[7]]
    );
    assert_eq!(near(&store, ids[0], 0.1), [ids[0]]);
    // Without a position, nothing is near; an item in the Trash still
    // finds those out of it.
    assert_eq!(near(&store, ids[6], 100.0), []);
    assert_eq!(near(&store, ids[8], 0.4), [ids[0], ids[1]]);
    // Nor is a missing item.
    let gone = MediaItemId::new(999).expect("an id");
    assert_eq!(near(&store, gone, 100.0), []);
}

#[test]
fn reaches_as_far_east_and_west_near_the_poles() {
    // A degree of longitude is 23 km at 78° N: the box widens with it.
    let (lat, lon) = (78.22, 15.65);
    let near_pole = 90.0 - 0.5 / KM_PER_DEGREE;
    let (store, ids) = library(&[
        Some((lat, lon)),
        offset(lat, lon, 0.0, 1.8),
        offset(lat, lon, 0.0, -2.2),
        // Half a kilometre from the pole, and across it.
        Some((near_pole, 10.0)),
        Some((near_pole, -170.0)),
    ]);
    assert_eq!(near(&store, ids[0], 2.0), [ids[0], ids[1]]);
    assert_eq!(near(&store, ids[0], 2.5), [ids[0], ids[1], ids[2]]);
    assert_eq!(near(&store, ids[3], 0.9), [ids[3]]);
    assert_eq!(near(&store, ids[3], 1.1), [ids[3], ids[4]]);
}

#[test]
fn reaches_across_the_antimeridian() {
    // Fiji: 0.01° of longitude is about a kilometre either side of 180°.
    let (store, ids) = library(&[
        Some((-16.8, 179.995)),
        Some((-16.8, -179.996)),
        Some((-16.8, 179.98)),
        Some((-16.8, -179.975)),
        Some((-16.8, 0.0)),
    ]);
    assert_eq!(near(&store, ids[0], 1.5), [ids[0], ids[1]]);
    assert_eq!(near(&store, ids[1], 1.5), [ids[0], ids[1]]);
    assert_eq!(near(&store, ids[0], 3.0), [ids[0], ids[1], ids[2]]);
    assert_eq!(near(&store, ids[2], 5.0), [ids[0], ids[1], ids[2], ids[3]]);
}

#[test]
fn the_box_holds_the_whole_distance() {
    for (latitude, longitude) in [(0.0, 0.0), (45.0, 179.9), (-60.0, -179.95), (89.0, 0.0)] {
        for km in [0.1, 1.0, 25.0, 100.0] {
            let [south, north, west, east] = bounding_box(latitude, longitude, km);
            // Every point at `km`, all around: inside the box.
            for step in 0..360 {
                let bearing = f64::from(step).to_radians();
                let angle = km / EARTH_RADIUS_KM;
                let (lat, lon) = (latitude.to_radians(), longitude.to_radians());
                let to_lat =
                    (lat.sin() * angle.cos() + lat.cos() * angle.sin() * bearing.cos()).asin();
                let to_lon = lon
                    + (bearing.sin() * angle.sin() * lat.cos())
                        .atan2(angle.cos() - lat.sin() * to_lat.sin());
                let (to_lat, mut to_lon) = (to_lat.to_degrees(), to_lon.to_degrees());
                if to_lon > 180.0 {
                    to_lon -= 360.0;
                } else if to_lon < -180.0 {
                    to_lon += 360.0;
                }
                let slack = 1e-9;
                assert!(to_lat >= south - slack && to_lat <= north + slack);
                let inside = if west <= east {
                    to_lon >= west - slack && to_lon <= east + slack
                } else {
                    to_lon >= west - slack || to_lon <= east + slack
                };
                assert!(inside, "{latitude}, {longitude}, {km} km, bearing {step}°");
            }
        }
    }
}
