// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! `cargo xtask fetch-outline`: downloads the pinned Natural Earth land
//! file into `places/`, checks its SHA-256, and writes the world outline
//! `crates/places/data/land-110m.bin` that `glister-places` is built with.
//!
//! The outline is committed: this only runs to make it again, and gives
//! the same bytes from the same file. Source and licence (public domain):
//! `docs/places.md`. Needs `curl`.

use std::fs;

use glister_places::outline::{Point, encode};
use serde_json::Value;

use crate::fetch_models::{Asset, fetch};
use crate::workspace_root;

/// Natural Earth 5.1.2, from its repository at that release's commit.
const LAND: Asset = Asset {
    directory: "places",
    file: "ne_110m_land.geojson",
    url: "https://raw.githubusercontent.com/nvkelso/natural-earth-vector/f1890d9f152c896d250a77557a5751a93d494776/geojson/ne_110m_land.geojson",
    sha256: "9e0729ee253ca7d7a5c4ae9395fb1902264c5377c52e224d13dd85010e2835d9",
};

const OUTLINE: &str = "crates/places/data/land-110m.bin";

pub(crate) fn run() -> Result<(), String> {
    fetch(&LAND)?;
    let root = workspace_root();
    let source = root.join(LAND.directory).join(LAND.file);
    let text =
        fs::read_to_string(&source).map_err(|error| format!("{}: {error}", source.display()))?;
    let rings = rings(&text)?;
    let outline = encode(&rings)?;

    let target = root.join(OUTLINE);
    let partial = root.join(format!("{OUTLINE}.part"));
    fs::write(&partial, &outline).map_err(|error| format!("{}: {error}", partial.display()))?;
    fs::rename(&partial, &target).map_err(|error| format!("{}: {error}", target.display()))?;
    println!(
        "{OUTLINE}: {} rings, {} points, {} bytes",
        rings.len(),
        rings.iter().map(Vec::len).sum::<usize>(),
        outline.len()
    );
    Ok(())
}

/// The rings of every polygon of a GeoJSON feature collection, outer
/// rings and holes alike, each without the last point that repeats its
/// first.
fn rings(text: &str) -> Result<Vec<Vec<Point>>, String> {
    let bad = |what: &str| format!("{}: {what}", LAND.file);
    let document: Value = serde_json::from_str(text).map_err(|error| bad(&error.to_string()))?;
    let features = document["features"]
        .as_array()
        .ok_or_else(|| bad("no features"))?;
    let mut rings = Vec::new();
    for feature in features {
        let geometry = &feature["geometry"];
        if geometry["type"] != "Polygon" {
            return Err(bad("a geometry that is not a polygon"));
        }
        let polygon = geometry["coordinates"]
            .as_array()
            .ok_or_else(|| bad("a polygon without rings"))?;
        for ring in polygon {
            let mut points = ring
                .as_array()
                .ok_or_else(|| bad("a ring that is not a list"))?
                .iter()
                .map(|position| {
                    let degrees = |index: usize, limit: f64| {
                        position[index]
                            .as_f64()
                            .filter(|value| value.abs() <= limit)
                            .ok_or_else(|| bad("a bad position"))
                    };
                    Ok(Point {
                        longitude: degrees(0, 180.0)?,
                        latitude: degrees(1, 90.0)?,
                    })
                })
                .collect::<Result<Vec<Point>, String>>()?;
            if points.len() < 4 || points.first() != points.last() {
                return Err(bad("a ring that is not closed"));
            }
            points.pop();
            rings.push(points);
        }
    }
    Ok(rings)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rings_come_from_every_polygon_without_their_closing_point() {
        let text = r#"{"type":"FeatureCollection","features":[
            {"type":"Feature","geometry":{"type":"Polygon","coordinates":[
                [[0,0],[10,0],[10,10],[0,0]],
                [[2,1],[3,1],[3,2],[2,1]]]}},
            {"type":"Feature","geometry":{"type":"Polygon","coordinates":[
                [[-180,-90],[180,-90],[180,-80],[-180,-90]]]}}]}"#;
        let rings = rings(text).expect("rings");
        assert_eq!(rings.len(), 3);
        assert_eq!(rings[0].len(), 3);
        assert_eq!(
            rings[2][1],
            Point {
                latitude: -90.0,
                longitude: 180.0
            }
        );
    }

    #[test]
    fn what_is_not_closed_polygons_is_refused() {
        for text in [
            "{}",
            r#"{"features":[{"geometry":{"type":"Point","coordinates":[0,0]}}]}"#,
            r#"{"features":[{"geometry":{"type":"Polygon","coordinates":[[[0,0],[1,0],[1,1],[0,1]]]}}]}"#,
            r#"{"features":[{"geometry":{"type":"Polygon","coordinates":[[[0,0],[200,0],[1,1],[0,0]]]}}]}"#,
        ] {
            assert!(rings(text).is_err(), "{text}");
        }
    }
}
