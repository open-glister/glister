// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Writes the map's file: cuts each level's shapes in tiles and encodes
//! them ([`encode`]). The layout is in [`super`]'s documentation.

use super::{
    GRID, HEADER_LEN, Label, Layer, MAGIC, MAX_BITS, Point, VERSION, rows, write_number, zigzag,
};

/// A level of detail to write: its shapes, whole, by layer.
#[derive(Debug, Clone, Default)]
pub struct LevelSource {
    /// The zoom it is drawn from.
    pub from_zoom: f32,
    /// It is cut in `2^bits` tiles across the world.
    pub bits: u32,
    /// The shapes of each layer, in [`Layer::ALL`]'s order: closed rings
    /// for an area, without the point that repeats the first, to fill
    /// with the even-odd rule; lines otherwise.
    pub shapes: [Vec<Vec<Point>>; 6],
}

impl LevelSource {
    pub fn new(from_zoom: f32, bits: u32) -> Self {
        Self {
            from_zoom,
            bits,
            shapes: Default::default(),
        }
    }
}

/// Writes `levels`, the widest view first, and `labels` in the format
/// [`super::Outlines`] reads. The same input gives the same bytes.
pub fn encode(levels: &[LevelSource], labels: &[Label]) -> Result<Vec<u8>, String> {
    let ordered = levels
        .windows(2)
        .all(|pair| pair[0].from_zoom < pair[1].from_zoom);
    if levels.is_empty() || !ordered {
        return Err("the levels must go from the widest view to the closest".to_owned());
    }
    let mut level_bytes = Vec::new();
    let mut starts = Vec::new();
    let mut tile_bytes = Vec::new();
    for level in levels {
        if level.bits > MAX_BITS || !level.from_zoom.is_finite() {
            return Err(format!("a level of 2^{} tiles", level.bits));
        }
        level_bytes.extend(level.from_zoom.to_le_bytes());
        level_bytes.extend(level.bits.to_le_bytes());
        let (columns, rows) = (1_u32 << level.bits, rows(level.bits));
        let mut tiles: Vec<[Vec<Vec<Point>>; 6]> =
            vec![Default::default(); (columns * rows) as usize];
        for layer in Layer::ALL {
            let mut place = |column: u32, row: u32, shapes: Vec<Vec<Point>>| {
                tiles[(row * columns + column) as usize][layer as usize] = shapes;
            };
            cut(
                level.shapes[layer as usize].clone(),
                layer.is_area(),
                (GRID as i32) >> level.bits,
                (0, columns, 0, rows),
                &mut place,
            );
        }
        for (index, tile) in tiles.iter().enumerate() {
            let start = u32::try_from(tile_bytes.len())
                .map_err(|_| "more tile bytes than the format counts".to_owned())?;
            starts.extend(start.to_le_bytes());
            if tile.iter().all(Vec::is_empty) {
                continue;
            }
            let size = (GRID as i32) >> level.bits;
            let origin = [
                (index as u32 % columns) as i32 * size,
                (index as u32 / columns) as i32 * size,
            ];
            for shapes in tile {
                write_number(&mut tile_bytes, shapes.len() as u32);
                for shape in shapes {
                    write_number(&mut tile_bytes, shape.len() as u32);
                    let mut previous = origin;
                    for point in shape {
                        for axis in 0..2 {
                            write_number(&mut tile_bytes, zigzag(point[axis] - previous[axis]));
                        }
                        previous = *point;
                    }
                }
            }
        }
        let end = u32::try_from(tile_bytes.len())
            .map_err(|_| "more tile bytes than the format counts".to_owned())?;
        starts.extend(end.to_le_bytes());
    }

    let mut label_bytes = Vec::new();
    for label in labels {
        let length = u8::try_from(label.name.len())
            .map_err(|_| format!("a name of {} bytes", label.name.len()))?;
        label_bytes.extend(label.x.to_le_bytes());
        label_bytes.extend(label.y.to_le_bytes());
        label_bytes.extend([label.kind as u8, label.from, label.until, length]);
        label_bytes.extend(label.name.as_bytes());
    }

    let count = |length: usize, what: &str| {
        u32::try_from(length).map_err(|_| format!("more {what} than the format counts"))
    };
    let mut bytes = Vec::with_capacity(
        HEADER_LEN + level_bytes.len() + starts.len() + label_bytes.len() + tile_bytes.len(),
    );
    bytes.extend_from_slice(MAGIC);
    for field in [
        VERSION,
        count(levels.len(), "levels")?,
        count(labels.len(), "labels")?,
        count(label_bytes.len(), "label bytes")?,
    ] {
        bytes.extend(field.to_le_bytes());
    }
    bytes.extend(level_bytes);
    bytes.extend(starts);
    bytes.extend(label_bytes);
    bytes.extend(tile_bytes);
    Ok(bytes)
}

/// Gives `place` the part of `shapes` in each tile of the columns and
/// rows `tiles` (first column, the one past the last, and the same for
/// rows), the tiles being `size` steps wide: halves the tiles and the
/// shapes with them until one tile is left.
fn cut(
    shapes: Vec<Vec<Point>>,
    areas: bool,
    size: i32,
    tiles: (u32, u32, u32, u32),
    place: &mut impl FnMut(u32, u32, Vec<Vec<Point>>),
) {
    let (west, east, north, south) = tiles;
    if shapes.is_empty() {
        return;
    }
    if east - west == 1 && south - north == 1 {
        place(west, north, shapes);
        return;
    }
    // Across the longer side.
    let (axis, middle) = if east - west >= south - north {
        (0, west + (east - west) / 2)
    } else {
        (1, north + (south - north) / 2)
    };
    let line = middle as i32 * size;
    let (mut low, mut high) = (Vec::new(), Vec::new());
    for shape in shapes {
        let (least, most) = shape.iter().fold((i32::MAX, i32::MIN), |(least, most), p| {
            (least.min(p[axis]), most.max(p[axis]))
        });
        if most <= line {
            low.push(shape);
        } else if least >= line {
            high.push(shape);
        } else if areas {
            low.extend(ring_side(&shape, axis, line, true));
            high.extend(ring_side(&shape, axis, line, false));
        } else {
            low.extend(line_side(&shape, axis, line, true));
            high.extend(line_side(&shape, axis, line, false));
        }
    }
    if axis == 0 {
        cut(low, areas, size, (west, middle, north, south), place);
        cut(high, areas, size, (middle, east, north, south), place);
    } else {
        cut(low, areas, size, (west, east, north, middle), place);
        cut(high, areas, size, (west, east, middle, south), place);
    }
}

/// Where the segment from `a` to `b`, which crosses `line` along `axis`,
/// meets it. The same for both sides of the line, so the two halves of a
/// shape meet exactly.
fn crossing(a: Point, b: Point, axis: usize, line: i32) -> Point {
    let other = 1 - axis;
    let along = f64::from(line - a[axis]) / f64::from(b[axis] - a[axis]);
    let mut point = [line; 2];
    point[other] = (f64::from(a[other]) + along * f64::from(b[other] - a[other])).round() as i32;
    point
}

/// Whether a coordinate is on the kept side of `line`, the line included.
fn kept(coordinate: i32, line: i32, low: bool) -> bool {
    if low {
        coordinate <= line
    } else {
        coordinate >= line
    }
}

/// The part of a closed ring on one side of `line` along `axis`: the ring
/// with what is beyond replaced by a run along the line. Nothing when
/// that part has no area.
fn ring_side(ring: &[Point], axis: usize, line: i32, low: bool) -> Option<Vec<Point>> {
    let mut side: Vec<Point> = Vec::with_capacity(ring.len());
    let mut push = |point: Point| {
        if side.last() != Some(&point) {
            side.push(point);
        }
    };
    for (index, &b) in ring.iter().enumerate() {
        let a = ring[(index + ring.len() - 1) % ring.len()];
        let (a_kept, b_kept) = (kept(a[axis], line, low), kept(b[axis], line, low));
        if a_kept != b_kept && a[axis] != line && b[axis] != line {
            push(crossing(a, b, axis, line));
        }
        if b_kept {
            push(b);
        }
    }
    if side.len() > 1 && side.first() == side.last() {
        side.pop();
    }
    let has_area = side.len() >= 3 && side.iter().any(|point| point[axis] != line);
    has_area.then_some(side)
}

/// The pieces of a line on one side of `line` along `axis`. A piece that
/// only runs along the line goes to the low side.
fn line_side(shape: &[Point], axis: usize, line: i32, low: bool) -> Vec<Vec<Point>> {
    let mut pieces = Vec::new();
    let mut piece: Vec<Point> = Vec::new();
    let mut finish = |piece: &mut Vec<Point>| {
        let along = piece.iter().all(|point| point[axis] == line);
        if piece.len() > 1 && (low || !along) {
            pieces.push(std::mem::take(piece));
        }
        piece.clear();
    };
    for (index, &b) in shape.iter().enumerate() {
        let b_kept = kept(b[axis], line, low);
        if index > 0 {
            let a = shape[index - 1];
            let a_kept = kept(a[axis], line, low);
            if a_kept != b_kept && a[axis] != line && b[axis] != line {
                let meets = crossing(a, b, axis, line);
                if a_kept {
                    piece.push(meets);
                    finish(&mut piece);
                } else {
                    piece.push(meets);
                }
            } else if a_kept && !b_kept {
                finish(&mut piece);
            }
        }
        if b_kept {
            piece.push(b);
        }
    }
    finish(&mut piece);
    pieces
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Twice the area of a ring, signed.
    fn area(ring: &[Point]) -> i64 {
        ring.iter()
            .enumerate()
            .map(|(index, a)| {
                let b = ring[(index + 1) % ring.len()];
                i64::from(a[0]) * i64::from(b[1]) - i64::from(b[0]) * i64::from(a[1])
            })
            .sum()
    }

    #[test]
    fn a_ring_cut_in_two_keeps_its_area() {
        // An L, whose inner corner the line passes beside.
        let ring = vec![[0, 0], [40, 0], [40, 10], [10, 10], [10, 30], [0, 30]];
        for (axis, line) in [(0, 5), (0, 10), (0, 25), (1, 5), (1, 10), (1, 20)] {
            let low = ring_side(&ring, axis, line, true).expect("a low side");
            let high = ring_side(&ring, axis, line, false).expect("a high side");
            assert_eq!(area(&low) + area(&high), area(&ring), "{axis} {line}");
            assert!(low.iter().all(|point| point[axis] <= line));
            assert!(high.iter().all(|point| point[axis] >= line));
        }
        // A line along its edge leaves nothing beyond.
        assert!(ring_side(&ring, 0, 40, false).is_none());
        assert_eq!(ring_side(&ring, 0, 40, true), Some(ring));
    }

    #[test]
    fn a_line_cut_in_two_meets_itself_at_the_cut() {
        let line = vec![[0, 0], [10, 10], [20, 0], [30, 10]];
        let low = line_side(&line, 1, 5, true);
        let high = line_side(&line, 1, 5, false);
        assert_eq!(
            low,
            [vec![[0, 0], [5, 5]], vec![[15, 5], [20, 0], [25, 5]],]
        );
        assert_eq!(
            high,
            [vec![[5, 5], [10, 10], [15, 5]], vec![[25, 5], [30, 10]],]
        );
        // A piece along the cut is kept once.
        let along = vec![[0, 5], [10, 5]];
        assert_eq!(line_side(&along, 1, 5, true), std::slice::from_ref(&along));
        assert!(line_side(&along, 1, 5, false).is_empty());
        // A point on the cut ends one piece and starts the other.
        let through = vec![[0, 0], [5, 5], [10, 10]];
        assert_eq!(line_side(&through, 1, 5, true), [vec![[0, 0], [5, 5]]]);
        assert_eq!(line_side(&through, 1, 5, false), [vec![[5, 5], [10, 10]]]);
    }
}
