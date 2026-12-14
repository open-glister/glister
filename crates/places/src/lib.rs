// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Offline reverse geocoding: the populated place nearest to a GPS position,
//! with its first-level region and its country; and the other way round,
//! the places of a name with their positions ([`Places::named`]). Also the
//! outlines of the world's land, to draw a small map from ([`outline`]), and
//! the map that pans and zooms ([`map`]).
//!
//! The data is GeoNames `cities5000` (CC BY 4.0), which `cargo xtask
//! fetch-places` turns into one compact binary index ([`build_index`]);
//! [`Places::load`] reads it with a single read. Sources, licence and the
//! required attribution: `docs/places.md`. Nothing here touches the network.
//!
//! Places are points on the unit sphere, kept in a static k-d tree over
//! their 3D coordinates (`tree`). The straight-line (chord) distance between
//! two points of a sphere grows with their great-circle distance, so the
//! nearest point in 3D is the nearest place on Earth: the antimeridian and
//! the poles need no special case.

mod index;
pub mod map;
mod names;
pub mod outline;
mod tree;

pub use index::{Entry, build_index};

use std::io;
use std::path::Path;
use std::sync::OnceLock;

use index::{NO_REGION, Record, Strings};

/// Mean Earth radius (IUGG), in kilometres.
pub const EARTH_RADIUS_KM: f64 = 6371.0088;

/// Beyond this distance, [`Places::nearest`] names no place.
///
/// Neighbouring places of the index are less than 93 km apart in 99 % of
/// cases (GeoNames 2026-11-10), so inhabited land is almost always within
/// 100 km of one. Further out the position is at sea, in a desert, on ice or
/// in wilderness, where a town name would mislead more than it helps. Up to
/// this distance the nearest place's region and country are usually still
/// right even when the town is not, and [`Place::distance_km`] lets the
/// caller say "near".
pub const MAX_DISTANCE_KM: f64 = 100.0;

/// The place nearest to a position.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Place<'a> {
    /// The populated place, as GeoNames names it (usually its local name).
    pub name: &'a str,
    /// First-level administrative region, when GeoNames knows it.
    pub region: Option<&'a str>,
    /// Country name, in English.
    pub country: &'a str,
    /// Great-circle distance from the position to the place.
    pub distance_km: f64,
}

/// A place found by its name.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Named<'a> {
    pub name: &'a str,
    pub region: Option<&'a str>,
    pub country: &'a str,
    /// Its position in decimal degrees (WGS 84), to about a metre.
    pub latitude: f64,
    pub longitude: f64,
}

/// The loaded place index.
#[derive(Debug)]
pub struct Places {
    /// In k-d tree order (`tree`).
    records: Vec<Record>,
    strings: Strings,
    /// The places by name (`names`), made by the first search by name.
    names: OnceLock<Vec<(Box<str>, u32)>>,
}

impl Places {
    /// Reads an index written by [`build_index`] with one read.
    pub fn load(path: &Path) -> io::Result<Self> {
        Self::from_bytes(&std::fs::read(path)?)
    }

    /// Parses an index written by [`build_index`]. A malformed index is an
    /// [`io::ErrorKind::InvalidData`] error.
    pub fn from_bytes(bytes: &[u8]) -> io::Result<Self> {
        let (records, strings) = index::parse(bytes)?;
        Ok(Self {
            records,
            strings,
            names: OnceLock::new(),
        })
    }

    /// The number of places in the index.
    pub fn len(&self) -> usize {
        self.records.len()
    }

    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    /// The place nearest to a position in decimal degrees (WGS 84, as in
    /// EXIF), or `None` beyond [`MAX_DISTANCE_KM`] or for an invalid
    /// position. Any finite longitude is accepted; latitude must lie in
    /// -90..=90.
    pub fn nearest(&self, latitude: f64, longitude: f64) -> Option<Place<'_>> {
        if !(-90.0..=90.0).contains(&latitude) || !longitude.is_finite() {
            return None;
        }
        let query = unit_vector(latitude, longitude).map(|coordinate| coordinate as f32);
        let limit = chord_for_km(MAX_DISTANCE_KM).powi(2) as f32;
        let (record, squared_chord) = tree::nearest(&self.records, query, limit)?;
        Some(Place {
            name: self.strings.get(record.name),
            region: (record.region != NO_REGION).then(|| self.strings.get(record.region)),
            country: self.strings.get(record.country),
            distance_km: km_for_chord(f64::from(squared_chord).sqrt()),
        })
    }

    /// The places whose name starts with `text`, whatever its case and
    /// accents, a hyphen being a space: alphabetical, so the name typed in
    /// full comes first, and places of one name by population, largest
    /// first, then by country and region. Of the places a reader could not
    /// tell apart (one name, region and country), only the largest is
    /// given. Nothing for a blank `text`.
    ///
    /// The first call sorts the names (a few tens of milliseconds); each
    /// call then is a binary search.
    pub fn named(&self, text: &str) -> impl Iterator<Item = Named<'_>> {
        let folded = names::fold(text.trim_start());
        let found: Vec<u32> = if folded.is_empty() {
            Vec::new()
        } else {
            let names = self
                .names
                .get_or_init(|| names::sorted(&self.records, &self.strings));
            names::starting_with(names, &folded).collect()
        };
        found.into_iter().map(move |index| {
            let record = &self.records[index as usize];
            let [x, y, z] = record.point.map(f64::from);
            Named {
                name: self.strings.get(record.name),
                region: (record.region != NO_REGION).then(|| self.strings.get(record.region)),
                country: self.strings.get(record.country),
                latitude: z.clamp(-1.0, 1.0).asin().to_degrees(),
                longitude: y.atan2(x).to_degrees(),
            }
        })
    }
}

/// The great-circle distance in kilometres between two positions, each a
/// latitude and a longitude in decimal degrees. Measured through the
/// chord, as [`Places::nearest`] measures: the antimeridian and the poles
/// need no special case.
pub fn distance_km(from: (f64, f64), to: (f64, f64)) -> f64 {
    let (a, b) = (unit_vector(from.0, from.1), unit_vector(to.0, to.1));
    let chord = ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt();
    km_for_chord(chord)
}

/// The point of the unit sphere at a latitude and longitude in degrees.
fn unit_vector(latitude: f64, longitude: f64) -> [f64; 3] {
    let (latitude, longitude) = (latitude.to_radians(), longitude.to_radians());
    [
        latitude.cos() * longitude.cos(),
        latitude.cos() * longitude.sin(),
        latitude.sin(),
    ]
}

/// The chord of the unit sphere subtending a great-circle distance.
fn chord_for_km(distance_km: f64) -> f64 {
    2.0 * (distance_km / (2.0 * EARTH_RADIUS_KM)).sin()
}

/// The great-circle distance subtended by a chord of the unit sphere.
fn km_for_chord(chord: f64) -> f64 {
    2.0 * EARTH_RADIUS_KM * (chord / 2.0).min(1.0).asin()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An index of named places, all in "Region", "Country".
    fn index(places: &[(f64, f64, &str)]) -> Places {
        let entries: Vec<Entry> = places
            .iter()
            .map(|&(latitude, longitude, name)| Entry {
                latitude,
                longitude,
                name: name.to_owned(),
                region: Some("Region".to_owned()),
                country: "Country".to_owned(),
                population: 0,
            })
            .collect();
        Places::from_bytes(&build_index(&entries)).expect("a built index parses")
    }

    fn name_at(places: &Places, latitude: f64, longitude: f64) -> Option<&str> {
        places.nearest(latitude, longitude).map(|place| place.name)
    }

    /// Kilometres per degree along a great circle.
    const KM_PER_DEGREE: f64 = EARTH_RADIUS_KM * std::f64::consts::PI / 180.0;

    #[test]
    fn great_circle_distance_matches_a_known_value() {
        // Paris to London, 343.5 km on the mean sphere.
        let paris_london = distance_km((48.8566, 2.3522), (51.5074, -0.1278));
        assert!((paris_london - 343.5).abs() < 0.5);
        assert!((km_for_chord(chord_for_km(343.5)) - 343.5).abs() < 1e-9);
        // Across the antimeridian, and from pole to pole.
        let across = distance_km((-16.8, 179.9), (-16.8, -179.9));
        assert!((across - 0.2 * KM_PER_DEGREE * 16.8_f64.to_radians().cos()).abs() < 0.01);
        let poles = distance_km((90.0, 0.0), (-90.0, 0.0));
        assert!((poles - 180.0 * KM_PER_DEGREE).abs() < 1e-6);
    }

    #[test]
    fn crosses_the_antimeridian() {
        // Naive longitude differences would pick "West" (0.95° vs 359.85°).
        let places = index(&[(-16.8, 179.9, "East"), (-16.8, -179.0, "West")]);
        let place = places.nearest(-16.8, -179.95).expect("East is 16 km away");
        assert_eq!(place.name, "East");
        let expected = 0.15 * KM_PER_DEGREE * 16.8_f64.to_radians().cos();
        assert!((place.distance_km - expected).abs() < 0.1, "{place:?}");
        assert_eq!(places.nearest(-16.8, 180.0), places.nearest(-16.8, -180.0));
        assert_eq!(name_at(&places, -16.8, 179.0 + 360.0), Some("East"));
    }

    #[test]
    fn handles_the_poles() {
        let places = index(&[
            (89.5, 10.0, "Near"),
            (89.0, -170.0, "Across"),
            (-89.5, 45.0, "South"),
        ]);
        // Every longitude is the same pole.
        for longitude in [-180.0, -170.0, 0.0, 10.0, 123.0, 180.0] {
            let place = places.nearest(90.0, longitude).expect("Near is 56 km away");
            assert_eq!(place.name, "Near");
            assert!((place.distance_km - 0.5 * KM_PER_DEGREE).abs() < 0.1);
            assert_eq!(name_at(&places, -90.0, longitude), Some("South"));
        }
        // On Across's meridian, but Near is closer over the pole:
        // 0.2° + 0.5° against 0.8°.
        let place = places.nearest(89.8, -170.0).expect("Near is 78 km away");
        assert_eq!(place.name, "Near");
        assert!((place.distance_km - 0.7 * KM_PER_DEGREE).abs() < 0.1);
    }

    #[test]
    fn names_nothing_beyond_the_cut_off() {
        let places = index(&[(0.0, 0.0, "Origin")]);
        let degrees = |km: f64| km / KM_PER_DEGREE;
        let place = places.nearest(0.0, degrees(99.0)).expect("within 100 km");
        assert!((place.distance_km - 99.0).abs() < 0.01);
        assert_eq!(name_at(&places, degrees(101.0), 0.0), None);
        assert_eq!(name_at(&places, 0.0, 180.0), None);
    }

    #[test]
    fn rejects_invalid_positions() {
        let places = index(&[(0.0, 0.0, "Origin")]);
        for (latitude, longitude) in [
            (f64::NAN, 0.0),
            (0.0, f64::NAN),
            (0.0, f64::INFINITY),
            (90.5, 0.0),
            (-91.0, 0.0),
        ] {
            assert_eq!(places.nearest(latitude, longitude), None);
        }
        assert_eq!(index(&[]).nearest(0.0, 0.0), None);
    }

    #[test]
    fn keeps_names_regions_and_countries() {
        let entries = [
            Entry {
                latitude: 64.1355,
                longitude: -21.8954,
                name: "Reykjavík".to_owned(),
                region: Some("Höfuðborgarsvæði".to_owned()),
                country: "Iceland".to_owned(),
                population: 118_918,
            },
            Entry {
                latitude: 0.0,
                longitude: 0.0,
                name: "Nowhere".to_owned(),
                region: None,
                country: "Iceland".to_owned(),
                population: 0,
            },
        ];
        let places = Places::from_bytes(&build_index(&entries)).expect("parses");
        assert_eq!(places.len(), 2);
        let place = places.nearest(64.14, -21.9).expect("nearby");
        assert_eq!(
            (place.name, place.region, place.country),
            ("Reykjavík", Some("Höfuðborgarsvæði"), "Iceland")
        );
        let place = places.nearest(0.1, 0.1).expect("nearby");
        assert_eq!((place.name, place.region), ("Nowhere", None));
    }

    /// The k-d tree finds what a scan of every place finds.
    #[test]
    fn tree_matches_a_full_scan() {
        let mut state = 0x9E37_79B9_7F4A_7C15_u64;
        let mut random = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 11) as f64 / (1_u64 << 53) as f64
        };
        let mut position = || {
            (
                (random() * 2.0 - 1.0).asin().to_degrees(),
                random() * 360.0 - 180.0,
            )
        };
        let points: Vec<(f64, f64, &str)> = (0..2_000)
            .map(|_| {
                let (latitude, longitude) = position();
                (latitude, longitude, "")
            })
            .collect();
        let places = index(&points);
        for _ in 0..2_000 {
            let (latitude, longitude) = position();
            let query = unit_vector(latitude, longitude).map(|coordinate| coordinate as f32);
            let (_, found) =
                tree::nearest(&places.records, query, f32::INFINITY).expect("not empty");
            let scanned = places
                .records
                .iter()
                .map(|record| tree::squared_distance(record.point, query))
                .fold(f32::INFINITY, f32::min);
            assert_eq!(found, scanned);
        }
    }

    #[test]
    fn finds_places_by_the_start_of_their_name() {
        let entry =
            |latitude, longitude, name: &str, region: Option<&str>, country: &str, population| {
                Entry {
                    latitude,
                    longitude,
                    name: name.to_owned(),
                    region: region.map(str::to_owned),
                    country: country.to_owned(),
                    population,
                }
            };
        let places = Places::from_bytes(&build_index(&[
            entry(
                33.66,
                -95.55,
                "Paris",
                Some("Texas"),
                "United States",
                24_000,
            ),
            entry(45.75, 4.85, "Lyon", Some("Rhône"), "France", 520_000),
            // Twice the same names: only the larger is given.
            entry(48.9, 2.4, "Paris", Some("Île-de-France"), "France", 5_000),
            entry(
                48.8566,
                2.3522,
                "Paris",
                Some("Île-de-France"),
                "France",
                2_100_000,
            ),
            entry(
                36.3,
                -88.32,
                "Paris",
                Some("Tennessee"),
                "United States",
                10_000,
            ),
            entry(43.2, -80.38, "Paris", Some("Ontario"), "Canada", 10_000),
            entry(
                45.43,
                4.39,
                "Saint-Étienne",
                Some("Loire"),
                "France",
                170_000,
            ),
            // Larger than any Paris, but of a longer name.
            entry(-37.9, 144.66, "Parisot", None, "Nowhere", 3_000_000),
        ]))
        .expect("parses");
        let found = |text: &str| -> Vec<(&str, Option<&str>, &str)> {
            places
                .named(text)
                .map(|place| (place.name, place.region, place.country))
                .collect()
        };

        // The name in full first, by population, then country.
        assert_eq!(
            found("par"),
            [
                ("Paris", Some("Île-de-France"), "France"),
                ("Paris", Some("Texas"), "United States"),
                ("Paris", Some("Ontario"), "Canada"),
                ("Paris", Some("Tennessee"), "United States"),
                ("Parisot", None, "Nowhere"),
            ]
        );
        // Whatever the case, the accents and the hyphens.
        let etienne = [("Saint-Étienne", Some("Loire"), "France")];
        assert_eq!(found("saint et"), etienne);
        assert_eq!(found("  SAINT-É"), etienne);
        assert_eq!(found("etienne"), []);
        assert_eq!(found(""), []);
        assert_eq!(found("  "), []);

        // With its position, to about a metre.
        let lyon = places.named("lyon").next().expect("Lyon");
        assert!((lyon.latitude - 45.75).abs() < 1e-5, "{lyon:?}");
        assert!((lyon.longitude - 4.85).abs() < 1e-5, "{lyon:?}");
        // The larger of the two places of one name, region and country.
        let paris = places.named("paris").next().expect("Paris");
        assert!((paris.latitude - 48.8566).abs() < 1e-5, "{paris:?}");
        // West of Greenwich and south of the equator.
        let texas = places.named("paris").nth(1).expect("Texas");
        assert!((texas.longitude + 95.55).abs() < 1e-5, "{texas:?}");
        let south = places.named("pariso").next().expect("Parisot");
        assert!((south.latitude + 37.9).abs() < 1e-5, "{south:?}");
        // The place found is the place nearest to its own position.
        assert_eq!(
            places
                .nearest(lyon.latitude, lyon.longitude)
                .map(|place| place.name),
            Some("Lyon")
        );
    }

    #[test]
    fn rejects_malformed_indexes() {
        let bytes = build_index(&[Entry {
            latitude: 1.0,
            longitude: 2.0,
            name: "Été".to_owned(),
            region: None,
            country: "Country".to_owned(),
            population: 5_000,
        }]);
        assert!(Places::from_bytes(&bytes).is_ok());
        let invalid = |bytes: &[u8]| {
            Places::from_bytes(bytes).expect_err("malformed").kind() == io::ErrorKind::InvalidData
        };
        assert!(invalid(&[]));
        assert!(invalid(&bytes[..bytes.len() - 1]));
        assert!(invalid(&[bytes.as_slice(), &[0]].concat()));
        let mut changed = bytes.clone();
        changed[0] = b'X'; // magic
        assert!(invalid(&changed));
        let mut changed = bytes.clone();
        changed[8] = 1; // version 1, without populations
        assert!(invalid(&changed));
        let mut changed = bytes.clone();
        changed[index::HEADER_LEN + 12] = 9; // name id out of range
        assert!(invalid(&changed));
        let mut changed = bytes.clone();
        let text = bytes.len() - "ÉtéCountry".len();
        changed[text + 1] = 0xFF; // splits "É": not UTF-8
        assert!(invalid(&changed));
        let mut changed = bytes;
        changed[index::HEADER_LEN + index::RECORD_LEN] = 1; // end inside "É"
        assert!(invalid(&changed));
    }
}
