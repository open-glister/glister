// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! `cargo xtask fetch-map`: downloads the pinned Natural Earth files the
//! map draws into `places/`, checks their SHA-256, and packs them into
//! one file, `places/map.bin` (layout in `glister_places::map`).
//!
//! Neither the files nor the map are committed. The build is
//! deterministic: the same files give the same bytes. Sources and licence
//! (public domain): `docs/places.md`. Needs `curl`.
//!
//! The map has three levels of detail ([`LEVELS`]). Each holds what
//! Natural Earth says shows at its zooms (its `min_zoom`), simplified to
//! less than half a pixel of its closest view.

use std::fs;

use glister_places::map::{
    GRID, Label, LabelKind, Layer, NEVER, Point,
    build::{LevelSource, encode},
    project,
};
use serde_json::Value;

use crate::fetch_models::{Asset, fetch};
use crate::workspace_root;

/// Natural Earth 5.1.2, as `fetch_outline` pins it: its repository's
/// files at that release's commit, kept unchanged in release `2` of
/// `open-glister/glister-models`.
macro_rules! natural_earth {
    ($file:literal, $sha256:literal) => {
        Asset {
            directory: "places",
            file: concat!($file, ".geojson"),
            url: concat!(
                "https://github.com/open-glister/glister-models/releases/download/2/",
                $file,
                ".geojson"
            ),
            sha256: $sha256,
        }
    };
}

/// The files of outlines, each with the layer its shapes go to.
const OUTLINES: [(Asset, Layer); 11] = [
    (
        natural_earth!(
            "ne_10m_land",
            "1ac90796408bc6ad6911d69448485d3c4dbf2190370080368a09976e1c9f7416"
        ),
        Layer::Land,
    ),
    (
        natural_earth!(
            "ne_10m_minor_islands",
            "8c933ca7a4760256bdc46408355706e39764b0fa01c160c28888b90b4faec29f"
        ),
        Layer::Land,
    ),
    (
        natural_earth!(
            "ne_10m_urban_areas",
            "5136ffd816a9b28c0f295e6797b4c03eaa421be80d78b90f542db4a932dd4497"
        ),
        Layer::BuiltUp,
    ),
    (LAKES, Layer::Lake),
    (
        natural_earth!(
            "ne_10m_lakes_europe",
            "b4dd9e7a5edd0d07b54768b5404d1ebe77f80b9d579c85fff65f90cf50369769"
        ),
        Layer::Lake,
    ),
    (
        natural_earth!(
            "ne_10m_lakes_north_america",
            "76f49d4b698f3529e690136a989713bcd3c028ade150346f4b358de9815cfc43"
        ),
        Layer::Lake,
    ),
    (
        natural_earth!(
            "ne_10m_rivers_lake_centerlines",
            "bb854a900ecbd3b408df46d5e16e3e0f974ba55993f9d8b5c26e855273c0905a"
        ),
        Layer::River,
    ),
    (
        natural_earth!(
            "ne_10m_rivers_europe",
            "90712202ac46985812e90840df9acd5101599a9c649868d5bc55ee96c2fedd4c"
        ),
        Layer::River,
    ),
    (
        natural_earth!(
            "ne_10m_rivers_north_america",
            "dcd2348655a5f3d0ea7be35024073ab24f09115d2e4efb77e7bc0a33567db682"
        ),
        Layer::River,
    ),
    (
        natural_earth!(
            "ne_10m_admin_1_states_provinces_lines",
            "1a1f30ccaaf4cc9c4bde34266f0b8cbb955d3a4cf254b756912255f2ec7c75b6"
        ),
        Layer::Division,
    ),
    (
        natural_earth!(
            "ne_10m_admin_0_boundary_lines_land",
            "74d9c16229c095fde65943a9919e337682f044bcebccb120764f38edf3b70f4a"
        ),
        Layer::Border,
    ),
];

/// The lakes of the whole world: their outlines and their names.
const LAKES: Asset = natural_earth!(
    "ne_10m_lakes",
    "2d036f53dedec578001c5c30c2959ee7d4eebc1306900fa4367c49929ec8f2d9"
);

/// The countries, for their names and where to write them: the 1:50m
/// file names every country and is a quarter of the 1:10m one.
const COUNTRIES: Asset = natural_earth!(
    "ne_50m_admin_0_countries",
    "3e458fc036ad0a66411f2c1e6cac49c5d7bfb81cb1123bc513b22511a2b7fdeb"
);

/// The regions' names and where to write them.
const REGIONS: Asset = natural_earth!(
    "ne_10m_admin_1_label_points",
    "73b90ea0d39cbc081bb9d993510e1fc6410dcc7f07c945a2aa725b70427d6854"
);

/// A level of detail to make.
struct Detail {
    /// The zoom it is drawn from.
    from_zoom: f32,
    /// It is cut in `2^bits` tiles across the world: a tile is 256 pixels
    /// wide at zoom `bits`.
    bits: u32,
    /// It holds what Natural Earth shows at this zoom or a wider view.
    holds: f64,
    /// How far a simplified shape may stray from the true one, in steps
    /// of the grid: 0.4 pixel of the closest view it is drawn in.
    tolerance: f64,
}

/// The whole world down to a continent; a country and its neighbours; a
/// region and closer, with everything, at full detail: the map stops at
/// about zoom 11, where 3 steps are 0.4 pixel.
const LEVELS: [Detail; 3] = [
    Detail {
        from_zoom: 0.0,
        bits: 2,
        holds: 4.0,
        tolerance: 200.0,
    },
    Detail {
        from_zoom: 5.0,
        bits: 5,
        holds: 6.5,
        tolerance: 50.0,
    },
    Detail {
        from_zoom: 7.0,
        bits: 7,
        holds: f64::INFINITY,
        tolerance: 3.0,
    },
];

/// The zoom a layer is drawn from: the built-up areas and the regions'
/// borders from the view of a region, about 500 m a pixel, as the
/// mockups show them (`docs/research/place-map-mockups.html`); wider,
/// they would crowd the map. The others from the widest view.
fn drawn_from(layer: Layer) -> f64 {
    match layer {
        Layer::BuiltUp | Layer::Division => 7.0,
        _ => 0.0,
    }
}

/// A shape as a file gives it: on the grid, with the zoom Natural Earth
/// shows it from.
struct Shape {
    points: Vec<Point>,
    min_zoom: f64,
}

pub(crate) fn run() -> Result<(), String> {
    let mut shapes: [Vec<Shape>; 6] = Default::default();
    for (asset, layer) in &OUTLINES {
        let features = features(asset)?;
        let read = outlines(&features, layer.is_area()).map_err(|what| named(asset, &what))?;
        println!(
            "{}: {} shapes, {} points",
            asset.file,
            read.len(),
            read.iter().map(|shape| shape.points.len()).sum::<usize>()
        );
        shapes[*layer as usize].extend(read);
    }

    let levels: Vec<LevelSource> = LEVELS
        .iter()
        .map(|detail| {
            let mut level = LevelSource::new(detail.from_zoom, detail.bits);
            for layer in Layer::ALL {
                level.shapes[layer as usize] = shapes[layer as usize]
                    .iter()
                    .filter(|shape| shape.min_zoom.max(drawn_from(layer)) <= detail.holds)
                    .filter_map(|shape| {
                        simplified(&shape.points, layer.is_area(), detail.tolerance)
                    })
                    .collect();
            }
            println!(
                "level from zoom {}: {} points",
                detail.from_zoom,
                level.shapes.iter().flatten().map(Vec::len).sum::<usize>()
            );
            level
        })
        .collect();

    let labels = labels()?;
    let map = encode(&levels, &labels)?;
    let target = workspace_root().join("places/map.bin");
    let partial = workspace_root().join("places/map.bin.part");
    fs::write(&partial, &map).map_err(|error| format!("{}: {error}", partial.display()))?;
    fs::rename(&partial, &target).map_err(|error| format!("{}: {error}", target.display()))?;
    println!(
        "places/map.bin: {} labels, {} bytes",
        labels.len(),
        map.len()
    );
    Ok(())
}

fn named(asset: &Asset, what: &str) -> String {
    format!("{}: {what}", asset.file)
}

/// Downloads `asset` if needed and reads its features.
fn features(asset: &Asset) -> Result<Vec<Value>, String> {
    fetch(asset)?;
    let source = workspace_root().join(asset.directory).join(asset.file);
    let text =
        fs::read_to_string(&source).map_err(|error| format!("{}: {error}", source.display()))?;
    let mut document: Value =
        serde_json::from_str(&text).map_err(|error| named(asset, &error.to_string()))?;
    match document["features"].take() {
        Value::Array(features) => Ok(features),
        _ => Err(named(asset, "no features")),
    }
}

/// A property of a feature, whose name Natural Earth writes in lower or
/// upper case from one file to another.
fn property<'a>(feature: &'a Value, name: &str) -> &'a Value {
    let properties = &feature["properties"];
    match &properties[name] {
        Value::Null => &properties[name.to_uppercase()],
        value => value,
    }
}

/// Where a longitude and a latitude are on the map's grid.
fn on_grid(longitude: f64, latitude: f64) -> Point {
    let (x, y) = project(latitude, longitude);
    [(x * GRID).round() as i32, (y * GRID).round() as i32]
}

/// A GeoJSON list of positions, on the grid, without the points that
/// repeat the one before.
fn positions(list: &Value) -> Result<Vec<Point>, String> {
    let mut points: Vec<Point> = Vec::new();
    for position in list.as_array().ok_or("positions that are not a list")? {
        let degrees = |index: usize, limit: f64| {
            position[index]
                .as_f64()
                .filter(|value| value.abs() <= limit)
                .ok_or("a bad position")
        };
        let point = on_grid(degrees(0, 180.0)?, degrees(1, 90.0)?);
        if points.last() != Some(&point) {
            points.push(point);
        }
    }
    Ok(points)
}

/// The shapes of `features`: the rings of their polygons, outer rings
/// and holes alike, each without the point that repeats its first, when
/// `areas`; their lines otherwise. A feature without geometry has none.
fn outlines(features: &[Value], areas: bool) -> Result<Vec<Shape>, String> {
    let mut shapes = Vec::new();
    for feature in features {
        let min_zoom = property(feature, "min_zoom").as_f64().unwrap_or(0.0);
        let geometry = &feature["geometry"];
        let coordinates = &geometry["coordinates"];
        let list = |value: &'_ Value| value.as_array().cloned().ok_or("a geometry without parts");
        // Each a list of positions.
        let parts: Vec<Value> = match (geometry["type"].as_str(), areas) {
            (None, _) => continue,
            (Some("Polygon"), true) | (Some("MultiLineString"), false) => list(coordinates)?,
            (Some("LineString"), false) => vec![coordinates.clone()],
            (Some("MultiPolygon"), true) => {
                let mut rings = Vec::new();
                for polygon in list(coordinates)? {
                    rings.extend(list(&polygon)?);
                }
                rings
            }
            (Some(other), _) => return Err(format!("an unexpected {other}")),
        };
        for part in &parts {
            let mut points = positions(part)?;
            if areas {
                if points.len() > 1 && points.first() == points.last() {
                    points.pop();
                }
                if points.len() < 3 {
                    continue;
                }
            } else if points.len() < 2 {
                continue;
            }
            shapes.push(Shape { points, min_zoom });
        }
    }
    Ok(shapes)
}

/// How far `point` is from the segment from `a` to `b`, squared.
fn distance_squared(point: Point, a: Point, b: Point) -> f64 {
    let [px, py] = point.map(f64::from);
    let [ax, ay] = a.map(f64::from);
    let [bx, by] = b.map(f64::from);
    let (dx, dy) = (bx - ax, by - ay);
    let length = dx * dx + dy * dy;
    let along = if length == 0.0 {
        0.0
    } else {
        (((px - ax) * dx + (py - ay) * dy) / length).clamp(0.0, 1.0)
    };
    (px - ax - along * dx).powi(2) + (py - ay - along * dy).powi(2)
}

/// The points of a line to keep so that it strays no further than
/// `tolerance` from the whole (Douglas and Peucker's method): its ends,
/// and between two points kept, the furthest from the segment that joins
/// them when it is beyond the tolerance.
fn kept(line: &[Point], tolerance: f64) -> Vec<Point> {
    let mut keep = vec![false; line.len()];
    let mut spans = vec![(0, line.len() - 1)];
    while let Some((first, last)) = spans.pop() {
        keep[first] = true;
        keep[last] = true;
        let furthest = (first + 1..last)
            .map(|index| {
                (
                    distance_squared(line[index], line[first], line[last]),
                    index,
                )
            })
            .max_by(|a, b| a.0.total_cmp(&b.0));
        if let Some((distance, index)) = furthest
            && distance > tolerance * tolerance
        {
            spans.push((first, index));
            spans.push((index, last));
        }
    }
    line.iter()
        .zip(keep)
        .filter_map(|(point, keep)| keep.then_some(*point))
        .collect()
}

/// A shape simplified to `tolerance`, or nothing when it is no larger
/// than twice that: under a pixel.
fn simplified(points: &[Point], area: bool, tolerance: f64) -> Option<Vec<Point>> {
    let extent = |axis: usize| {
        let coordinates = points.iter().map(|point| point[axis]);
        Some(f64::from(coordinates.clone().max()? - coordinates.min()?))
    };
    let (width, height) = (extent(0)?, extent(1)?);
    if width.max(height) <= 2.0 * tolerance {
        return None;
    }
    if !area {
        return Some(kept(points, tolerance));
    }
    // A ring is two lines, from its first point to the furthest from it
    // and back.
    let far = (0..points.len()).max_by_key(|&index| {
        let [dx, dy] = [0, 1].map(|axis| i64::from(points[index][axis] - points[0][axis]));
        dx * dx + dy * dy
    })?;
    let mut ring = kept(&points[..=far], tolerance);
    let back: Vec<Point> = points[far..].iter().chain(&points[..1]).copied().collect();
    ring.extend(&kept(&back, tolerance)[1..]);
    ring.pop();
    (ring.len() >= 3).then_some(ring)
}

/// A zoom of Natural Earth's as a level of the map, two to a zoom
/// (`glister_places::map::level_at`).
fn level(zoom: f64) -> u8 {
    (zoom * 2.0).round().clamp(0.0, f64::from(NEVER - 1)) as u8
}

/// The first level a region's name may show at, from Natural Earth's rank
/// of its region (2 for the largest): a country's regions show their
/// names once the view is about a thousand kilometres across.
fn region_level(scale_rank: f64) -> u8 {
    (8.0 + 1.5 * scale_rank).clamp(0.0, 40.0) as u8
}

fn label(
    name: &str,
    kind: LabelKind,
    (longitude, latitude): (f64, f64),
    from: u8,
    until: u8,
) -> Label {
    let [x, y] = on_grid(longitude, latitude);
    Label {
        x: x as u32,
        y: y as u32,
        kind,
        from,
        until,
        name: name.to_owned(),
    }
}

/// The names of countries, regions and lakes, each with the levels it
/// may show at: the countries by Natural Earth's rank, then the regions,
/// the largest first, then the lakes. Where each has room is decided with
/// the towns when the map is read (`glister_places::map::Names`).
fn labels() -> Result<Vec<Label>, String> {
    let mut labels: Vec<Label> = Vec::new();
    let text = |feature: &Value, name: &str| property(feature, name).as_str().map(str::to_owned);
    let number = |feature: &Value, name: &str| property(feature, name).as_f64();

    let mut countries = features(&COUNTRIES)?;
    countries.sort_by(|a, b| {
        let key = |feature: &Value| {
            (
                number(feature, "labelrank").unwrap_or(99.0),
                text(feature, "name"),
            )
        };
        let (a, b) = (key(a), key(b));
        a.0.total_cmp(&b.0).then(a.1.cmp(&b.1))
    });
    for country in &countries {
        let (Some(name), Some(x), Some(y)) = (
            text(country, "name"),
            number(country, "label_x"),
            number(country, "label_y"),
        ) else {
            continue;
        };
        let from = number(country, "min_label").unwrap_or(3.0);
        let until = number(country, "max_label").unwrap_or(8.0);
        labels.push(label(
            &name,
            LabelKind::Country,
            (x, y),
            level(from),
            level(until),
        ));
    }

    // A region has a point for each scale it is drawn at: the first is
    // kept.
    let mut seen = std::collections::HashSet::new();
    let mut regions: Vec<(f64, String, (f64, f64))> = Vec::new();
    for region in &features(&REGIONS)? {
        let position = &region["geometry"]["coordinates"];
        let (Some(name), Some(code), Some(x), Some(y)) = (
            text(region, "name"),
            text(region, "adm1_code"),
            position[0].as_f64(),
            position[1].as_f64(),
        ) else {
            continue;
        };
        if seen.insert(code) {
            let rank = number(region, "scalerank").unwrap_or(10.0);
            regions.push((rank, name, (x, y)));
        }
    }
    regions.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    for (rank, name, position) in &regions {
        labels.push(label(
            name,
            LabelKind::Region,
            *position,
            region_level(*rank),
            NEVER,
        ));
    }

    let mut lakes: Vec<(f64, String, (f64, f64))> = Vec::new();
    for lake in &features(&LAKES)? {
        let (Some(name), Some(from)) = (text(lake, "name"), number(lake, "min_label")) else {
            continue;
        };
        if let Some(middle) = on_water(&lake["geometry"]) {
            lakes.push((from, name, middle));
        }
    }
    lakes.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    for (from, name, position) in &lakes {
        labels.push(label(
            name,
            LabelKind::Water,
            *position,
            level(*from),
            NEVER,
        ));
    }
    Ok(labels)
}

/// Where a lake's name is written: on its largest ring, in the middle of
/// the widest stretch of water a parallel crosses, of those at a quarter,
/// half and three quarters of its height. On the water, whatever the
/// lake's shape.
fn on_water(geometry: &Value) -> Option<(f64, f64)> {
    let polygons = match geometry["type"].as_str()? {
        "Polygon" => vec![geometry["coordinates"].clone()],
        "MultiPolygon" => geometry["coordinates"].as_array()?.clone(),
        _ => return None,
    };
    let rings: Vec<Vec<(f64, f64)>> = polygons
        .iter()
        .filter_map(|polygon| {
            let ring = polygon[0].as_array()?;
            ring.iter()
                .map(|position| Some((position[0].as_f64()?, position[1].as_f64()?)))
                .collect()
        })
        .collect();
    let bounds = |ring: &[(f64, f64)]| {
        ring.iter().fold(
            (
                f64::INFINITY,
                f64::NEG_INFINITY,
                f64::INFINITY,
                f64::NEG_INFINITY,
            ),
            |(west, east, south, north), &(x, y)| {
                (west.min(x), east.max(x), south.min(y), north.max(y))
            },
        )
    };
    let largest = rings.iter().max_by(|a, b| {
        let size = |ring: &[(f64, f64)]| {
            let (west, east, south, north) = bounds(ring);
            (east - west) * (north - south)
        };
        size(a).total_cmp(&size(b))
    })?;
    let (_, _, south, north) = bounds(largest);
    let mut widest: Option<(f64, (f64, f64))> = None;
    for share in [0.25, 0.5, 0.75] {
        let latitude = south + share * (north - south);
        let mut crossings: Vec<f64> = largest
            .iter()
            .zip(largest.iter().cycle().skip(1))
            .filter(|(a, b)| (a.1 <= latitude) != (b.1 <= latitude))
            .map(|(a, b)| a.0 + (latitude - a.1) / (b.1 - a.1) * (b.0 - a.0))
            .collect();
        crossings.sort_by(f64::total_cmp);
        for water in crossings.chunks_exact(2) {
            let width = water[1] - water[0];
            if widest.is_none_or(|(other, _)| width > other) {
                widest = Some((width, ((water[0] + water[1]) / 2.0, latitude)));
            }
        }
    }
    widest.map(|(_, middle)| middle)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shapes_come_from_polygons_or_lines_on_the_grid() {
        let features: Vec<Value> = serde_json::from_str(
            r#"[
            {"properties":{"min_zoom":3.5},"geometry":{"type":"Polygon","coordinates":[
                [[0,0],[10,0],[10,10],[0,0]],
                [[2,1],[3,1],[3,2],[2,1]]]}},
            {"properties":{"MIN_ZOOM":7},"geometry":{"type":"MultiPolygon","coordinates":[
                [[[20,0],[30,0],[30,10],[20,0]]]]}},
            {"properties":{},"geometry":null}]"#,
        )
        .expect("features");
        let areas = outlines(&features, true).expect("areas");
        assert_eq!(areas.len(), 3);
        assert_eq!(areas[0].points.len(), 3, "without its closing point");
        assert_eq!((areas[0].min_zoom, areas[2].min_zoom), (3.5, 7.0));
        // 0° N, 0° E is the middle of the map.
        let middle = [
            (GRID / 2.0) as i32,
            (GRID * glister_places::map::HEIGHT / 2.0).round() as i32,
        ];
        assert_eq!(areas[0].points[0], middle);
        assert!(
            outlines(&features, false).is_err(),
            "polygons are not lines"
        );

        let features: Vec<Value> = serde_json::from_str(
            r#"[
            {"properties":{},"geometry":{"type":"LineString","coordinates":[[0,0],[0,0],[1,1]]}},
            {"properties":{},"geometry":{"type":"MultiLineString","coordinates":[
                [[0,0],[1,1]],[[2,2],[200,2]]]}}]"#,
        )
        .expect("features");
        assert!(outlines(&features, false).is_err(), "200° east");
        let lines = outlines(&features[..1], false).expect("lines");
        assert_eq!(lines[0].points.len(), 2, "a repeated point is dropped");
        assert_eq!(lines[0].min_zoom, 0.0);
    }

    #[test]
    fn simplifying_keeps_what_strays_beyond_the_tolerance() {
        let line = [[0, 0], [100, 2], [200, 0], [300, 50], [400, 0]];
        assert_eq!(kept(&line, 5.0), [[0, 0], [200, 0], [300, 50], [400, 0]]);
        assert_eq!(kept(&line, 1.0), line);
        assert_eq!(kept(&line, 100.0), [[0, 0], [400, 0]]);

        // A square with a point on one side: the point goes, the corners
        // stay.
        let ring = [[0, 0], [50, 1], [100, 0], [100, 100], [0, 100]];
        assert_eq!(
            simplified(&ring, true, 5.0),
            Some(vec![[0, 0], [100, 0], [100, 100], [0, 100]])
        );
        // No larger than twice the tolerance: nothing.
        assert_eq!(simplified(&ring, true, 50.0), None);
        assert_eq!(simplified(&line[..2], false, 50.0), None);
        assert_eq!(
            simplified(&line, false, 100.0),
            Some(vec![[0, 0], [400, 0]])
        );
    }
}
