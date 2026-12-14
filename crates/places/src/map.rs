// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The map that pans and zooms: its projection ([`project`]), the file of
//! outlines it draws ([`Outlines`]), and which towns and names it writes
//! at each zoom ([`Names`]). No toolkit, and nothing here touches the
//! network.
//!
//! The map is in Mercator, cut at [`CUT_LATITUDE`] north and south: shapes
//! do not shift while panning, and zooming about a point is a scale. The
//! world is one unit wide and [`HEIGHT`] high, `x` growing eastwards from
//! 180° W and `y` southwards from the northern cut. A zoom of `z` draws
//! that unit over `256 × 2^z` pixels ([`world_pixels`]).
//!
//! # The file
//!
//! `cargo xtask fetch-map` writes it ([`build::encode`]) from Natural
//! Earth's files (`docs/places.md`). The format does not care where the
//! outlines come from: it holds shapes in six [`Layer`]s, at a few levels
//! of detail, each cut in square tiles, and the names of areas
//! ([`Label`]). Positions are whole steps of a grid of [`GRID`] across the
//! world's width, 9.6 m at the equator: an eighth of a pixel of the closest
//! view.
//!
//! Integers and floats are little-endian:
//!
//! | Bytes | Content |
//! |---|---|
//! | 8 | magic `GLISTMAP` |
//! | 4 | format version, `VERSION` |
//! | 4 | level count `L` |
//! | 4 | label count |
//! | 4 | label byte count `B` |
//! | 8 × `L` | each level, the widest view first: the zoom it is drawn from (`f32`) and `b` (`u32`): it has `2^b` tiles across the world |
//! | 4 × (`T` + 1), per level | where each of its `T` tiles starts in the tile bytes, row by row from the north-west, then where the last ends |
//! | `B` | the labels: `x` and `y` (`u32`), the kind (`u8`), the first level it may show at and the level it no longer shows from, two to a zoom ([`level_at`]; `u8` each), the name's length (`u8`), the name |
//! | the rest | the tiles |
//!
//! A tile holds, for each layer in [`Layer::ALL`]'s order, its shape count
//! then each shape: its point count, then each point as its difference
//! from the one before (from the tile's north-west corner for the first),
//! `x` then `y`. Every number of a tile is a variable-length integer
//! (seven bits a byte, the low ones first), the differences in zigzag
//! form.
//!
//! An area's shapes are closed rings cut to the tile, to fill with the
//! even-odd rule; the parts of a ring that run along the tile's edge are
//! the cut, not an outline ([`Tile::outlines`]). A line's shapes are its
//! pieces within the tile.

pub mod build;
mod names;

pub use names::{Area, NEVER, Names, Town, TownSize, level_at};

use std::io;
use std::path::Path;

/// The latitude the map is cut at, north and south: Mercator stretches
/// without end towards the poles.
pub const CUT_LATITUDE: f64 = 82.0;

/// The height of the map, its width being 1.
pub const HEIGHT: f64 = 0.846_801_740_677_337;

/// How many steps of the file's grid the world is wide.
pub const GRID: f64 = 4_194_304.0;

/// The equator's length in metres, on the mean sphere: the width of the
/// map, as long as a metre is at the equator.
pub const EQUATOR_M: f64 = 2.0 * std::f64::consts::PI * crate::EARTH_RADIUS_KM * 1000.0;

/// Where a position in decimal degrees is on the map. A latitude beyond
/// the cut is drawn at it.
pub fn project(latitude: f64, longitude: f64) -> (f64, f64) {
    let latitude = latitude.clamp(-CUT_LATITUDE, CUT_LATITUDE).to_radians();
    let north = (std::f64::consts::FRAC_PI_4 + latitude / 2.0).tan().ln();
    (
        (longitude + 180.0) / 360.0,
        HEIGHT / 2.0 - north / (2.0 * std::f64::consts::PI),
    )
}

/// The latitude and longitude of a point of the map, in decimal degrees.
pub fn unproject(x: f64, y: f64) -> (f64, f64) {
    let north = (HEIGHT / 2.0 - y) * 2.0 * std::f64::consts::PI;
    (
        (2.0 * north.exp().atan() - std::f64::consts::FRAC_PI_2).to_degrees(),
        x * 360.0 - 180.0,
    )
}

/// How many pixels wide the world is at a zoom.
pub fn world_pixels(zoom: f64) -> f64 {
    256.0 * zoom.exp2()
}

/// The zoom at which a pixel is `metres` of ground at a latitude.
pub fn zoom_for(metres_per_pixel: f64, latitude: f64) -> f64 {
    (EQUATOR_M * latitude.to_radians().cos() / metres_per_pixel / 256.0).log2()
}

/// The metres of ground a pixel covers at a zoom and a latitude.
pub fn metres_per_pixel(zoom: f64, latitude: f64) -> f64 {
    EQUATOR_M * latitude.to_radians().cos() / world_pixels(zoom)
}

/// What a shape of the file is, which says how it is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layer {
    /// Land, on the water: areas.
    Land,
    /// Built-up areas, on the land: areas.
    BuiltUp,
    /// Lakes, on the land: areas.
    Lake,
    /// Rivers: lines.
    River,
    /// Borders between regions of a country: lines.
    Division,
    /// Borders between countries: lines.
    Border,
}

impl Layer {
    /// The layers, in the file's order.
    pub const ALL: [Self; 6] = [
        Self::Land,
        Self::BuiltUp,
        Self::Lake,
        Self::River,
        Self::Division,
        Self::Border,
    ];

    /// Whether its shapes are areas (closed rings) rather than lines.
    pub fn is_area(self) -> bool {
        matches!(self, Self::Land | Self::BuiltUp | Self::Lake)
    }
}

/// A point of a shape, in steps of the grid: `x` then `y`.
pub type Point = [i32; 2];

/// What an area's name names, which says how it is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LabelKind {
    Country,
    Region,
    Water,
}

impl LabelKind {
    const ALL: [Self; 3] = [Self::Country, Self::Region, Self::Water];
}

/// The name of an area, written around a point of it, where it has room
/// ([`Names`]).
#[derive(Debug, Clone, PartialEq)]
pub struct Label {
    /// Where its middle is, in steps of the grid.
    pub x: u32,
    pub y: u32,
    pub kind: LabelKind,
    /// The first level it may show at, and the level it no longer shows
    /// from, [`NEVER`] for none ([`level_at`]).
    pub from: u8,
    pub until: u8,
    pub name: String,
}

const MAGIC: &[u8; 8] = b"GLISTMAP";
/// Changes whenever the layout does.
const VERSION: u32 = 1;
const HEADER_LEN: usize = 24;

/// A level of detail: the zoom it is drawn from, and its tiles.
#[derive(Debug, Clone)]
struct Level {
    from_zoom: f32,
    bits: u32,
    /// Where each tile starts in the tile bytes, and where the last ends.
    starts: Vec<u32>,
}

impl Level {
    fn columns(&self) -> u32 {
        1 << self.bits
    }

    fn rows(&self) -> u32 {
        rows(self.bits)
    }
}

/// How many rows of tiles cover the map's height when `2^bits` cover its
/// width.
fn rows(bits: u32) -> u32 {
    (HEIGHT * f64::from(1_u32 << bits)).ceil() as u32
}

/// The most tiles across the world a level can have: a tile is then 1,024
/// steps of the grid wide.
const MAX_BITS: u32 = 12;

/// The shapes of a tile, by layer.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Tile {
    /// Its north-west and south-east corners, in steps of the grid.
    pub corners: (Point, Point),
    shapes: [Vec<Vec<Point>>; 6],
}

impl Tile {
    /// The shapes of a layer: rings to fill for an area, lines otherwise.
    pub fn shapes(&self, layer: Layer) -> &[Vec<Point>] {
        &self.shapes[layer as usize]
    }

    /// The outlines of an area layer: its rings without the parts that
    /// run along the tile's edge, where the tile cut them, or along the
    /// map's southern edge, where the map is cut. Each is a line.
    pub fn outlines(&self, layer: Layer) -> Vec<Vec<Point>> {
        let (low, high) = self.corners;
        let south = (HEIGHT * GRID).round() as i32;
        let cut = |a: Point, b: Point| {
            (0..2).any(|axis| a[axis] == b[axis] && (a[axis] == low[axis] || a[axis] == high[axis]))
                || a[1] == south && b[1] == south
        };
        let mut lines = Vec::new();
        for ring in self.shapes(layer) {
            let first_of_ring = lines.len();
            let mut line: Vec<Point> = Vec::new();
            let closed = ring.iter().chain(ring.first());
            for (&a, &b) in ring.iter().zip(closed.skip(1)) {
                if cut(a, b) {
                    if !line.is_empty() {
                        lines.push(std::mem::take(&mut line));
                    }
                } else {
                    if line.is_empty() {
                        line.push(a);
                    }
                    line.push(b);
                }
            }
            // The line that ends where the ring closes goes on with the
            // one that started there.
            match lines.get_mut(first_of_ring) {
                Some(first) if !line.is_empty() && first.first() == ring.first() => {
                    line.pop();
                    line.append(first);
                    *first = line;
                }
                _ if !line.is_empty() => lines.push(line),
                _ => {}
            }
        }
        lines
    }
}

/// The loaded file of outlines.
#[derive(Debug)]
pub struct Outlines {
    levels: Vec<Level>,
    labels: Vec<Label>,
    /// The tiles, as the file holds them.
    tiles: Vec<u8>,
}

impl Outlines {
    /// Reads a file written by [`build::encode`] with one read.
    pub fn load(path: &Path) -> io::Result<Self> {
        Self::from_bytes(&std::fs::read(path)?)
    }

    /// Parses and checks a file written by [`build::encode`]. A malformed
    /// one is an [`io::ErrorKind::InvalidData`] error.
    pub fn from_bytes(bytes: &[u8]) -> io::Result<Self> {
        let invalid =
            |message: &str| io::Error::new(io::ErrorKind::InvalidData, format!("map: {message}"));
        let header = bytes
            .get(..HEADER_LEN)
            .ok_or_else(|| invalid("truncated header"))?;
        if &header[..MAGIC.len()] != MAGIC {
            return Err(invalid("not a map"));
        }
        let field = |position: usize| u32_at(header, MAGIC.len() + 4 * position);
        if field(0) != VERSION {
            return Err(invalid(&format!("unsupported version {}", field(0))));
        }
        let (level_count, label_count, label_len) =
            (field(1) as usize, field(2) as usize, field(3) as usize);
        let mut rest = &bytes[HEADER_LEN..];
        let mut take = |length: usize| {
            let (taken, after) = rest
                .split_at_checked(length)
                .ok_or_else(|| invalid("truncated"))?;
            rest = after;
            Ok::<&[u8], io::Error>(taken)
        };

        let level_bytes = take(level_count.saturating_mul(8))?;
        let mut levels: Vec<Level> = Vec::with_capacity(level_count);
        for level in level_bytes.chunks_exact(8) {
            let from_zoom = f32::from_bits(u32_at(level, 0));
            let bits = u32_at(level, 4);
            let follows = levels
                .last()
                .is_none_or(|previous| previous.from_zoom < from_zoom);
            if !from_zoom.is_finite() || bits > MAX_BITS || !follows {
                return Err(invalid("malformed level"));
            }
            levels.push(Level {
                from_zoom,
                bits,
                starts: Vec::new(),
            });
        }
        if levels.is_empty() {
            return Err(invalid("no level"));
        }
        for level in &mut levels {
            let count = (level.columns() * level.rows()) as usize + 1;
            level.starts = take(4 * count)?
                .chunks_exact(4)
                .map(|chunk| u32_at(chunk, 0))
                .collect();
        }

        let mut label_bytes = take(label_len)?;
        let mut labels = Vec::with_capacity(label_count.min(label_len));
        for _ in 0..label_count {
            let (fixed, after) = label_bytes
                .split_at_checked(12)
                .ok_or_else(|| invalid("truncated label"))?;
            let (name, after) = after
                .split_at_checked(usize::from(fixed[11]))
                .ok_or_else(|| invalid("truncated label"))?;
            label_bytes = after;
            labels.push(Label {
                x: u32_at(fixed, 0),
                y: u32_at(fixed, 4),
                kind: *LabelKind::ALL
                    .get(usize::from(fixed[8]))
                    .ok_or_else(|| invalid("unknown kind of label"))?,
                from: fixed[9],
                until: fixed[10],
                name: std::str::from_utf8(name)
                    .map_err(|_| invalid("a name is not UTF-8"))?
                    .to_owned(),
            });
        }
        if !label_bytes.is_empty() {
            return Err(invalid("size does not match the header"));
        }

        let outlines = Self {
            levels,
            labels,
            tiles: rest.to_vec(),
        };
        let end = outlines.levels.last().and_then(|level| level.starts.last());
        if end.is_none_or(|&end| end as usize != outlines.tiles.len()) {
            return Err(invalid("size does not match the header"));
        }
        // Every tile reads to its end, so drawing one cannot fail.
        for (index, level) in outlines.levels.iter().enumerate() {
            let ordered = level.starts.windows(2).all(|pair| pair[0] <= pair[1]);
            let within = level
                .starts
                .last()
                .is_some_and(|&end| end as usize <= outlines.tiles.len());
            if !ordered || !within {
                return Err(invalid("malformed tile list"));
            }
            for row in 0..level.rows() {
                for column in 0..level.columns() {
                    outlines
                        .read_tile(index, column, row)
                        .ok_or_else(|| invalid("malformed tile"))?;
                }
            }
        }
        Ok(outlines)
    }

    /// The level of detail to draw at a zoom: the last one drawn from
    /// that zoom or a wider view.
    pub fn level_at(&self, zoom: f64) -> usize {
        self.levels
            .iter()
            .rposition(|level| f64::from(level.from_zoom) <= zoom)
            .unwrap_or(0)
    }

    /// How many tiles a level has across the world and down the map.
    pub fn tiles_of(&self, level: usize) -> (u32, u32) {
        (self.levels[level].columns(), self.levels[level].rows())
    }

    /// A tile of a level, by its column and row from the north-west.
    /// Empty beyond the map.
    pub fn tile(&self, level: usize, column: u32, row: u32) -> Tile {
        self.read_tile(level, column, row).unwrap_or_default()
    }

    /// The names of areas.
    pub fn labels(&self) -> &[Label] {
        &self.labels
    }

    fn read_tile(&self, level: usize, column: u32, row: u32) -> Option<Tile> {
        let level = self.levels.get(level)?;
        if column >= level.columns() || row >= level.rows() {
            return None;
        }
        let index = (row * level.columns() + column) as usize;
        let mut bytes = self
            .tiles
            .get(level.starts[index] as usize..level.starts[index + 1] as usize)?;
        let size = (GRID as i32) >> level.bits;
        let origin = [column as i32 * size, row as i32 * size];
        let mut tile = Tile {
            corners: (origin, [origin[0] + size, origin[1] + size]),
            shapes: Default::default(),
        };
        if bytes.is_empty() {
            return Some(tile);
        }
        for shapes in &mut tile.shapes {
            let count = read_number(&mut bytes)?;
            for _ in 0..count {
                let length = read_number(&mut bytes)? as usize;
                // A point takes two bytes at least.
                if length > bytes.len() / 2 {
                    return None;
                }
                let mut shape = Vec::with_capacity(length);
                let mut point = origin;
                for _ in 0..length {
                    for coordinate in &mut point {
                        let step = unzigzag(read_number(&mut bytes)?);
                        *coordinate = coordinate.checked_add(step)?;
                    }
                    shape.push(point);
                }
                shapes.push(shape);
            }
        }
        bytes.is_empty().then_some(tile)
    }
}

/// The little-endian `u32` at `offset`; callers checked the length.
fn u32_at(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
    ])
}

/// Reads a variable-length integer off the front of `bytes`.
fn read_number(bytes: &mut &[u8]) -> Option<u32> {
    let mut number = 0_u32;
    for shift in (0..35).step_by(7) {
        let (&byte, rest) = bytes.split_first()?;
        *bytes = rest;
        number |= u32::from(byte & 0x7f).checked_shl(shift)?;
        if byte & 0x80 == 0 {
            return Some(number);
        }
    }
    None
}

fn write_number(bytes: &mut Vec<u8>, mut number: u32) {
    while number >= 0x80 {
        bytes.push(number as u8 | 0x80);
        number >>= 7;
    }
    bytes.push(number as u8);
}

fn zigzag(step: i32) -> u32 {
    ((step << 1) ^ (step >> 31)) as u32
}

fn unzigzag(number: u32) -> i32 {
    (number >> 1) as i32 ^ -((number & 1) as i32)
}

#[cfg(test)]
mod tests {
    use super::build::{LevelSource, encode};
    use super::*;

    #[test]
    fn the_projection_spans_the_stated_rectangle_and_reads_back() {
        let close = |a: f64, b: f64| (a - b).abs() < 1e-12;
        let (x, y) = project(0.0, 0.0);
        assert!(close(x, 0.5) && close(y, HEIGHT / 2.0));
        let (west, north) = project(CUT_LATITUDE, -180.0);
        assert!(close(west, 0.0) && close(north, 0.0), "{north}");
        let (east, south) = project(-CUT_LATITUDE, 180.0);
        assert!(close(east, 1.0) && close(south, HEIGHT), "{south}");
        // Beyond the cut is drawn at it.
        assert_eq!(project(89.0, 10.0), project(CUT_LATITUDE, 10.0));
        for (latitude, longitude) in [(46.433, 6.9114), (-33.87, 151.21), (64.15, -21.94)] {
            let (x, y) = project(latitude, longitude);
            let (read_latitude, read_longitude) = unproject(x, y);
            assert!((read_latitude - latitude).abs() < 1e-9, "{read_latitude}");
            assert!((read_longitude - longitude).abs() < 1e-9);
        }
        // Mercator keeps shapes: a small step north is as long on the map
        // as the same distance east, here at 60° N where a degree of
        // longitude is half a degree of latitude.
        let (x0, y0) = project(60.0, 10.0);
        let (x1, _) = project(60.0, 10.002);
        let (_, y1) = project(60.001, 10.0);
        assert!(((x1 - x0) / (y0 - y1) - 1.0).abs() < 1e-4);
    }

    #[test]
    fn zooms_and_metres_per_pixel_agree() {
        // The world is 256 pixels wide at zoom 0.
        assert_eq!(world_pixels(0.0), 256.0);
        let zoom = zoom_for(120.0, 46.4);
        assert!((metres_per_pixel(zoom, 46.4) - 120.0).abs() < 1e-9);
        // Closer to a pole, the same zoom shows less ground a pixel.
        assert!(metres_per_pixel(zoom, 60.0) < 120.0);
    }

    #[test]
    fn numbers_read_back_as_written() {
        for number in [0, 1, 127, 128, 300, 1 << 24, u32::MAX] {
            let mut bytes = Vec::new();
            write_number(&mut bytes, number);
            let mut reading = bytes.as_slice();
            assert_eq!(read_number(&mut reading), Some(number));
            assert!(reading.is_empty());
        }
        for step in [0, 1, -1, 63, -64, 1 << 24, -(1 << 24), i32::MAX, i32::MIN] {
            assert_eq!(unzigzag(zigzag(step)), step);
        }
        // Small steps either way take one byte.
        assert!(zigzag(-64) < 128 && zigzag(63) < 128);
        // Cut short, and longer than a `u32`.
        assert_eq!(read_number(&mut [0x80_u8].as_slice()), None);
        assert_eq!(read_number(&mut [0xff_u8; 6].as_slice()), None);
    }

    /// A level of four tiles across holding a square of land over the
    /// middle of the map, a river across it, and nothing else.
    fn level() -> LevelSource {
        let size = GRID as i32 / 4;
        let mut level = LevelSource::new(2.0, 2);
        level.shapes[Layer::Land as usize].push(vec![
            [size / 2, size / 2],
            [size * 5 / 2, size / 2],
            [size * 5 / 2, size * 3 / 2],
            [size / 2, size * 3 / 2],
        ]);
        level.shapes[Layer::River as usize].push(vec![[10, 20], [size + 7, 40], [size + 9, 50]]);
        level
    }

    fn label() -> Label {
        Label {
            x: 5,
            y: 6,
            kind: LabelKind::Water,
            from: 10,
            until: 24,
            name: "Léman".to_owned(),
        }
    }

    #[test]
    fn a_file_reads_back_as_written_cut_in_tiles() {
        let mut wide = LevelSource::new(0.0, 0);
        wide.shapes[Layer::River as usize].push(vec![[1, 2], [3, -4 + 100]]);
        let bytes = encode(&[wide, level()], &[label()]).expect("encodes");
        let outlines = Outlines::from_bytes(&bytes).expect("reads");
        assert_eq!(outlines.labels(), [label()]);
        assert_eq!(outlines.level_at(-1.0), 0);
        assert_eq!(outlines.level_at(1.9), 0);
        assert_eq!(outlines.level_at(2.0), 1);
        assert_eq!(outlines.level_at(20.0), 1);
        assert_eq!(outlines.tiles_of(0), (1, 1));
        assert_eq!(outlines.tiles_of(1), (4, 4));
        assert_eq!(
            outlines.tile(0, 0, 0).shapes(Layer::River),
            [vec![[1, 2], [3, 96]]]
        );

        let size = GRID as i32 / 4;
        // The land's corner tile holds its quarter there, cut along the
        // tile's edges.
        let corner = outlines.tile(1, 0, 0);
        assert_eq!(corner.corners, ([0, 0], [size, size]));
        let ring = &corner.shapes(Layer::Land)[0];
        let mut sorted = ring.clone();
        sorted.sort_unstable();
        assert_eq!(
            sorted,
            [
                [size / 2, size / 2],
                [size / 2, size],
                [size, size / 2],
                [size, size]
            ]
        );
        // Its outline there is the land's own edges, not the cut.
        let outline = corner.outlines(Layer::Land);
        assert_eq!(outline.len(), 1);
        let mut edge = outline[0].clone();
        edge.sort_unstable();
        assert_eq!(
            edge,
            [[size / 2, size / 2], [size / 2, size], [size, size / 2]]
        );
        // A tile wholly inside the land is all land, without outline.
        let inside = outlines.tile(1, 1, 0);
        assert_eq!(inside.shapes(Layer::Land).len(), 1);
        assert!(
            inside
                .outlines(Layer::Land)
                .iter()
                .all(|line| line.iter().all(|point| point[1] == size / 2))
        );
        // The river is in the two tiles it crosses, cut where they meet.
        let west = &corner.shapes(Layer::River)[0];
        assert_eq!((west[0], west.len()), ([10, 20], 2));
        assert_eq!(west[1][0], size);
        let east = &inside.shapes(Layer::River)[0];
        assert_eq!(east[0], west[1]);
        assert_eq!(east[1..], [[size + 7, 40], [size + 9, 50]]);
        // Beyond the map, and where nothing is: empty.
        assert_eq!(outlines.tile(1, 9, 9), Tile::default());
        assert!(outlines.tile(1, 3, 3).shapes(Layer::Land).is_empty());
    }

    #[test]
    fn what_is_not_a_map_is_refused() {
        let bytes = encode(&[level()], &[label()]).expect("encodes");
        assert!(Outlines::from_bytes(&bytes).is_ok());
        assert!(Outlines::from_bytes(&[]).is_err());
        assert!(Outlines::from_bytes(&bytes[..bytes.len() - 1]).is_err());
        assert!(Outlines::from_bytes(&[bytes.as_slice(), &[0]].concat()).is_err());
        let mut other = bytes.clone();
        other[0] = b'X';
        assert!(Outlines::from_bytes(&other).is_err());
        let mut newer = bytes.clone();
        newer[8] = 2;
        assert!(Outlines::from_bytes(&newer).is_err());
        // A tile whose bytes are not shapes.
        let mut broken = bytes.clone();
        let last = broken.len() - 1;
        broken[last] = 0xff;
        assert!(Outlines::from_bytes(&broken).is_err());
        // Levels out of order, and none.
        assert!(encode(&[level(), LevelSource::new(1.0, 0)], &[]).is_err());
        assert!(encode(&[], &[]).is_err());
    }
}
