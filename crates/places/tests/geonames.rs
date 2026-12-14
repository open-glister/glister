// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Known positions against the real index, built by `cargo xtask
//! fetch-places` from the pinned GeoNames files.

use std::path::Path;

use glister_places::Places;

fn places() -> Places {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../places/places.bin");
    Places::load(&path).expect("run `cargo xtask fetch-places`")
}

/// Name, region and country at a position.
fn at(places: &Places, latitude: f64, longitude: f64) -> Option<(&str, Option<&str>, &str)> {
    places
        .nearest(latitude, longitude)
        .map(|place| (place.name, place.region, place.country))
}

#[test]
#[ignore = "needs `cargo xtask fetch-places`"]
fn names_capitals() {
    let places = places();
    // Notre-Dame de Paris. GeoNames also lists the arrondissements as
    // places, so other points of Paris get "Paris 04 Hôtel-de-Ville" and the like.
    assert_eq!(
        at(&places, 48.8530, 2.3499),
        Some(("Paris", Some("Île-de-France"), "France"))
    );
    // Hallgrímskirkja.
    assert_eq!(
        at(&places, 64.1417, -21.9266),
        Some(("Reykjavík", Some("Capital Region"), "Iceland"))
    );
}

#[test]
#[ignore = "needs `cargo xtask fetch-places`"]
fn crosses_the_antimeridian() {
    // Taveuni, Fiji, east of 180°: the nearest place, Savusavu, is west of it.
    let places = places();
    let place = places.nearest(-16.80, -179.97).expect("Savusavu");
    assert_eq!(
        (place.name, place.region, place.country),
        ("Savusavu", Some("Northern"), "Fiji")
    );
    assert!((place.distance_km - 74.0).abs() < 1.0, "{place:?}");
}

#[test]
#[ignore = "needs `cargo xtask fetch-places`"]
fn handles_the_far_north_and_the_poles() {
    let places = places();
    assert_eq!(
        at(&places, 78.2232, 15.6267),
        Some(("Longyearbyen", Some("Svalbard"), "Svalbard and Jan Mayen"))
    );
    // Longyearbyen, the nearest place, is 1,310 km from the North Pole.
    for longitude in [-180.0, 0.0, 15.6, 123.0, 180.0] {
        assert_eq!(at(&places, 90.0, longitude), None);
        assert_eq!(at(&places, -90.0, longitude), None);
    }
}

#[test]
#[ignore = "needs `cargo xtask fetch-places`"]
fn names_nothing_at_sea() {
    // Mid-Atlantic, 1,400 km from the Azores.
    assert_eq!(at(&places(), 30.0, -40.0), None);
}

#[test]
#[ignore = "needs `cargo xtask fetch-places`"]
fn finds_towns_by_name() {
    let places = places();
    let named = |text: &str| -> Vec<(&str, &str)> {
        places
            .named(text)
            .map(|place| (place.name, place.country))
            .collect()
    };
    // Namesakes by population, largest first: the capital, then Paris,
    // Texas, then Paris, Ontario.
    let paris = named("paris");
    assert_eq!(
        paris[..3],
        [
            ("Paris", "France"),
            ("Paris", "United States"),
            ("Paris", "Canada")
        ]
    );
    assert_eq!(named("reykjavik"), [("Reykjavík", "Iceland")]);
    assert_eq!(named("saint etienne")[0], ("Saint-Étienne", "France"));
    // A town's own position names it.
    let town = places.named("reykjavik").next().expect("found");
    assert_eq!(
        at(&places, town.latitude, town.longitude),
        Some(("Reykjavík", Some("Capital Region"), "Iceland"))
    );
}
