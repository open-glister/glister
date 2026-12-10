// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Outlines of the world's land, to draw a map from, and the projection
//! that lays them flat ([`equal_earth`]).
//!
//! The data is Natural Earth's land (public domain) at two scales: 1:110m
//! for a map of the whole world and 1:50m for a map of a part of it.
//! `cargo xtask fetch-outline` turns them into `data/land-110m.bin` and
//! `data/land-50m.bin` ([`encode`]). Those files are committed and built
//! into the library: [`Outline::world`] and [`Outline::detailed`] read no
//! file. Source and licence: `docs/places.md`.
//!
//! An outline is a list of closed rings. A ring inside another is a hole
//! in it (the Caspian Sea), so they are filled with the even-odd rule.
//!
//! The format, little-endian: the ring count (`u16`); then for each ring
//! its point count (`u16`) and its points, each a longitude and a latitude
//! (`i16`: [`i16::MAX`] is 180° east or 90° north). A step is 0.0055° of
//! longitude, about 600 m at the equator.

use std::sync::OnceLock;

/// Natural Earth 1:110m land, as [`encode`] wrote it.
const WORLD: &[u8] = include_bytes!("../data/land-110m.bin");

/// Natural Earth 1:50m land, as [`encode`] wrote it.
const DETAILED: &[u8] = include_bytes!("../data/land-50m.bin");

/// A point of an outline, in decimal degrees (WGS 84).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Point {
    pub latitude: f64,
    pub longitude: f64,
}

/// Outlines of land: closed rings, to fill with the even-odd rule.
#[derive(Debug, Clone, PartialEq)]
pub struct Outline {
    rings: Vec<Vec<Point>>,
}

impl Outline {
    /// The world's land, at a scale for a map of the whole world.
    pub fn world() -> &'static Self {
        static WORLD_OUTLINE: OnceLock<Outline> = OnceLock::new();
        WORLD_OUTLINE
            .get_or_init(|| Self::decode(WORLD).expect("the built-in outline is well formed"))
    }

    /// The world's land, at a scale for a map a thousand kilometres wide
    /// or more: twelve times the points of [`Outline::world`].
    pub fn detailed() -> &'static Self {
        static DETAILED_OUTLINE: OnceLock<Outline> = OnceLock::new();
        DETAILED_OUTLINE
            .get_or_init(|| Self::decode(DETAILED).expect("the built-in outline is well formed"))
    }

    /// Reads what [`encode`] wrote; `None` when `bytes` is not that.
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        let mut values = bytes.chunks(2).map(|pair| <[u8; 2]>::try_from(pair).ok());
        let mut next = || values.next().flatten();
        let ring_count = u16::from_le_bytes(next()?);
        let mut rings = Vec::with_capacity(usize::from(ring_count));
        for _ in 0..ring_count {
            let point_count = u16::from_le_bytes(next()?);
            let mut ring = Vec::with_capacity(usize::from(point_count));
            for _ in 0..point_count {
                let longitude = i16::from_le_bytes(next()?);
                let latitude = i16::from_le_bytes(next()?);
                ring.push(Point {
                    latitude: f64::from(latitude) * 90.0 / STEPS,
                    longitude: f64::from(longitude) * 180.0 / STEPS,
                });
            }
            rings.push(ring);
        }
        // Nothing follows the last ring.
        values.next().is_none().then_some(Self { rings })
    }

    /// The rings, each closed: its last point joins its first.
    pub fn rings(&self) -> impl Iterator<Item = &[Point]> {
        self.rings.iter().map(Vec::as_slice)
    }
}

/// How many steps the format divides 180° of longitude or 90° of latitude
/// into.
const STEPS: f64 = i16::MAX as f64;

/// Writes `rings` in the format [`Outline::decode`] reads. A ring's last
/// point is not repeated after its first. Fails on more rings, or more
/// points in a ring, than the format counts.
pub fn encode(rings: &[Vec<Point>]) -> Result<Vec<u8>, String> {
    let count = |length: usize| {
        u16::try_from(length).map_err(|_| format!("{length} is more than the format counts"))
    };
    let mut bytes = Vec::new();
    bytes.extend(count(rings.len())?.to_le_bytes());
    for ring in rings {
        bytes.extend(count(ring.len())?.to_le_bytes());
        for point in ring {
            // In range for any position on Earth; `as` saturates the rest.
            let longitude = (point.longitude / 180.0 * STEPS).round() as i16;
            let latitude = (point.latitude / 90.0 * STEPS).round() as i16;
            bytes.extend(longitude.to_le_bytes());
            bytes.extend(latitude.to_le_bytes());
        }
    }
    Ok(bytes)
}

/// Half the width of the world in [`equal_earth`]: the equator runs from
/// minus this to this.
pub const EQUAL_EARTH_HALF_WIDTH: f64 = 2.706_629_983_696_075;

/// Half the height of the world in [`equal_earth`]: the poles are at minus
/// this (south) and this (north).
pub const EQUAL_EARTH_HALF_HEIGHT: f64 = 1.317_362_759_157_413;

/// Where a position in decimal degrees is on a flat map of the world in
/// the Equal Earth projection (Šavrič, Patterson and Jenny, 2018): `x`
/// grows eastwards and `y` northwards, from the map's centre (0° N, 0° E).
///
/// Equal Earth keeps areas true and the continents' shapes familiar, and
/// its parallels are straight, so the world fits a rectangle about twice as
/// wide as high.
pub fn equal_earth(latitude: f64, longitude: f64) -> (f64, f64) {
    const A1: f64 = 1.340_264;
    const A2: f64 = -0.081_106;
    const A3: f64 = 0.000_893;
    const A4: f64 = 0.003_796;
    let m = 3.0_f64.sqrt() / 2.0;
    let theta = (m * latitude.to_radians().sin()).asin();
    let (theta2, theta6) = (theta.powi(2), theta.powi(6));
    let x = longitude.to_radians() * theta.cos()
        / (m * (A1 + 3.0 * A2 * theta2 + theta6 * (7.0 * A3 + 9.0 * A4 * theta2)));
    let y = theta * (A1 + A2 * theta2 + theta6 * (A3 + A4 * theta2));
    (x, y)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn point(latitude: f64, longitude: f64) -> Point {
        Point {
            latitude,
            longitude,
        }
    }

    #[test]
    fn an_outline_reads_back_as_written() {
        let rings = vec![
            vec![point(0.0, 0.0), point(90.0, 180.0), point(-90.0, -180.0)],
            vec![point(48.85, 2.35), point(-33.87, 151.21)],
            Vec::new(),
        ];
        let outline = Outline::decode(&encode(&rings).expect("encodes")).expect("decodes");
        let read: Vec<&[Point]> = outline.rings().collect();
        assert_eq!(read.len(), 3);
        // The corners of the world are exact, and the rest within a step.
        assert_eq!(read[0], rings[0].as_slice());
        for (read, written) in read[1].iter().zip(&rings[1]) {
            assert!((read.latitude - written.latitude).abs() < 0.003, "{read:?}");
            assert!(
                (read.longitude - written.longitude).abs() < 0.006,
                "{read:?}"
            );
        }
        assert!(read[2].is_empty());
    }

    #[test]
    fn what_is_not_an_outline_is_refused() {
        let bytes = encode(&[vec![point(1.0, 2.0)]]).expect("encodes");
        assert!(Outline::decode(&bytes).is_some());
        // Cut short, an odd byte, and bytes after the last ring.
        assert!(Outline::decode(&bytes[..bytes.len() - 2]).is_none());
        assert!(Outline::decode(&bytes[..bytes.len() - 1]).is_none());
        assert!(Outline::decode(&[bytes.as_slice(), &[0, 0]].concat()).is_none());
        assert!(Outline::decode(&[]).is_none());
        // More rings than the format counts.
        assert!(encode(&vec![Vec::new(); 70_000]).is_err());
    }

    /// Whether `ring` holds the position, by the even-odd rule.
    fn holds(ring: &[Point], latitude: f64, longitude: f64) -> bool {
        let mut inside = false;
        for (index, a) in ring.iter().enumerate() {
            let b = ring[(index + 1) % ring.len()];
            if (a.latitude > latitude) != (b.latitude > latitude) {
                let crossing = a.longitude
                    + (latitude - a.latitude) / (b.latitude - a.latitude)
                        * (b.longitude - a.longitude);
                inside ^= longitude < crossing;
            }
        }
        inside
    }

    #[test]
    fn the_world_has_land_where_there_is_some() {
        let detailed = Outline::detailed();
        for world in [Outline::world(), detailed] {
            let on_land = |latitude, longitude| {
                world
                    .rings()
                    .filter(|ring| holds(ring, latitude, longitude))
                    .count()
                    % 2
                    == 1
            };
            // Central France, Kansas, the Australian outback, Antarctica.
            assert!(on_land(46.5, 2.5));
            assert!(on_land(38.5, -98.0));
            assert!(on_land(-25.0, 134.0));
            assert!(on_land(-85.0, 0.0));
            // The mid-Atlantic, the mid-Pacific, and the Caspian Sea: a
            // hole.
            assert!(!on_land(30.0, -40.0));
            assert!(!on_land(0.0, -150.0));
            assert!(!on_land(42.0, 51.0));
        }
        // Only the detailed outline tells Majorca from the sea around it.
        let majorca = |outline: &Outline| outline.rings().any(|ring| holds(ring, 39.6, 2.9));
        assert!(majorca(detailed) && !majorca(Outline::world()));
    }

    #[test]
    fn equal_earth_spans_the_stated_rectangle() {
        let close = |a: f64, b: f64| (a - b).abs() < 1e-9;
        let (x, y) = equal_earth(0.0, 0.0);
        assert!(close(x, 0.0) && close(y, 0.0));
        let (east, _) = equal_earth(0.0, 180.0);
        let (west, _) = equal_earth(0.0, -180.0);
        assert!(close(east, EQUAL_EARTH_HALF_WIDTH), "{east}");
        assert!(close(west, -EQUAL_EARTH_HALF_WIDTH));
        let (_, north) = equal_earth(90.0, 0.0);
        let (_, south) = equal_earth(-90.0, 0.0);
        assert!(close(north, EQUAL_EARTH_HALF_HEIGHT), "{north}");
        assert!(close(south, -EQUAL_EARTH_HALF_HEIGHT));
        // East is to the right and north is up; the poles are narrower
        // than the equator.
        let (x, y) = equal_earth(48.85, 2.35);
        assert!(x > 0.0 && y > 0.0);
        let (pole, _) = equal_earth(90.0, 180.0);
        assert!(pole > 0.0 && pole < EQUAL_EARTH_HALF_WIDTH);
    }
}
