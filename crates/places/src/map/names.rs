// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! What the map writes over its outlines ([`Names`]): the towns of the
//! place index, each a dot with its name on its right, and the names of
//! the countries, regions and lakes of the map's file. Each gets, once,
//! the level it shows from ([`thin`]), all of them together so that none
//! covers another: drawing is then a filter, never a decision taken for a
//! frame, so nothing flickers while panning.
//!
//! A level is half a zoom ([`level_at`]). What shows at a level keeps
//! showing at every closer one, up to its last for an area's name: dots
//! and names keep their size while the map grows under them, so two that
//! are clear of each other stay so.

use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};
use std::ops::Range;
use std::sync::Arc;

use super::{GRID, Label, LabelKind, project, world_pixels};
use crate::Places;

/// The level of what never shows, and the last level of what shows on.
pub const NEVER: u8 = u8::MAX;

/// The level a zoom is in: there are two to a zoom.
pub fn level_at(zoom: f64) -> u8 {
    (zoom * 2.0).floor().clamp(0.0, f64::from(NEVER - 1)) as u8
}

/// Something to write on the map: a dot with its name on its right, or a
/// name alone, centred.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Mark {
    /// Where it is on the map ([`super::project`]).
    x: f64,
    y: f64,
    /// The first level it may show at, and the level it no longer shows
    /// from, [`NEVER`] for none.
    from: u8,
    until: u8,
    /// The room its dot takes on each side of its point, in pixels; zero
    /// for a name alone.
    dot: f32,
    /// The width of its name, in pixels.
    name: f32,
}

/// The room a name takes above and under its middle, in pixels.
const NAME_HALF_HEIGHT: f64 = 7.0;

/// The side of the squares the map is divided in to find what is near,
/// in pixels.
const CELL: f64 = 96.0;

/// A box in pixels: left, top, right, bottom.
type Rect = [f64; 4];

/// Hashes a cell's two numbers by multiplying them: they are already
/// spread, and the default hasher is several times slower here.
#[derive(Default)]
struct CellHasher(u64);

impl Hasher for CellHasher {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.0 = (self.0 ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
        }
    }

    fn write_i32(&mut self, number: i32) {
        self.0 =
            (self.0.rotate_left(32) ^ u64::from(number as u32)).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    }
}

/// The boxes taken at a level, by the cells they touch.
#[derive(Default)]
struct Taken {
    cells: HashMap<(i32, i32), Vec<Rect>, BuildHasherDefault<CellHasher>>,
}

impl Taken {
    fn cells_of(rect: &Rect) -> impl Iterator<Item = (i32, i32)> + use<> {
        let cell = |pixels: f64| (pixels / CELL).floor() as i32;
        let (left, right) = (cell(rect[0]), cell(rect[2]));
        let (top, bottom) = (cell(rect[1]), cell(rect[3]));
        (left..=right).flat_map(move |x| (top..=bottom).map(move |y| (x, y)))
    }

    fn is_free(&self, rect: &Rect) -> bool {
        Self::cells_of(rect).all(|cell| {
            self.cells.get(&cell).is_none_or(|taken| {
                taken.iter().all(|other| {
                    rect[2] <= other[0]
                        || other[2] <= rect[0]
                        || rect[3] <= other[1]
                        || other[3] <= rect[1]
                })
            })
        })
    }

    fn take(&mut self, rect: Rect) {
        for cell in Self::cells_of(&rect) {
            self.cells.entry(cell).or_default().push(rect);
        }
    }
}

/// The boxes of a mark's dot and of its name at a scale, in pixels.
fn boxes(mark: &Mark, scale: f64) -> (Rect, Rect) {
    let (x, y) = (mark.x * scale, mark.y * scale);
    let (dot, name) = (f64::from(mark.dot), f64::from(mark.name));
    let (left, right) = if mark.dot > 0.0 {
        (x + dot, x + dot + name)
    } else {
        (x - name / 2.0, x + name / 2.0)
    };
    (
        [x - dot, y - dot, x + dot, y + dot],
        [left, y - NAME_HALF_HEIGHT, right, y + NAME_HALF_HEIGHT],
    )
}

/// The levels each of `marks` shows from, up to the level `last`: its
/// dot's, then its name's, [`NEVER`] for what has no room even there. The
/// marks come the most important first.
///
/// At each level, from the widest view, a dot shows where no dot or name
/// already shown is, and a name where it has room beside its dot; the
/// most important are served first. A name alone has no dot to wait for,
/// and gets its name's level for both. What no longer shows leaves its
/// room to the others.
fn thin(marks: &[Mark], last: u8) -> Vec<(u8, u8)> {
    let mut levels = vec![(NEVER, NEVER); marks.len()];
    let Some(first) = marks.iter().map(|mark| mark.from).min() else {
        return levels;
    };
    let mut waiting: Vec<usize> = (0..marks.len()).collect();
    let mut taken = Taken::default();
    for level in first..=last {
        let scale = world_pixels(f64::from(level) / 2.0);
        taken.cells.clear();
        for (mark, shown) in marks.iter().zip(&levels) {
            if level >= mark.until {
                continue;
            }
            let (dot, name) = boxes(mark, scale);
            if shown.0 != NEVER && mark.dot > 0.0 {
                taken.take(dot);
            }
            if shown.1 != NEVER {
                taken.take(name);
            }
        }
        waiting.retain(|&index| {
            let mark = &marks[index];
            if mark.from > level {
                return true;
            }
            if level >= mark.until {
                return false;
            }
            let (dot, name) = boxes(mark, scale);
            let shown = &mut levels[index];
            if mark.dot > 0.0 && shown.0 == NEVER {
                if !taken.is_free(&dot) {
                    return true;
                }
                shown.0 = level;
                taken.take(dot);
            }
            if !taken.is_free(&name) {
                return true;
            }
            shown.1 = level;
            if mark.dot <= 0.0 {
                shown.0 = level;
            }
            taken.take(name);
            false
        });
    }
    levels
}

/// How large a town is, which says how its dot and name are drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TownSize {
    /// A million people or more.
    City,
    /// A hundred thousand or more.
    Large,
    Small,
}

impl TownSize {
    fn of(population: u32) -> Self {
        match population {
            1_000_000.. => Self::City,
            100_000.. => Self::Large,
            _ => Self::Small,
        }
    }
}

/// The width a name takes for each of its characters, in pixels: an
/// estimate, as no font is at hand here. Countries and regions are
/// written in spaced capitals.
fn character_width(lettering: Result<TownSize, LabelKind>) -> f32 {
    match lettering {
        Ok(TownSize::City) => 7.6,
        Ok(TownSize::Large) => 6.8,
        Ok(TownSize::Small) => 6.0,
        Err(LabelKind::Country) => 10.0,
        Err(LabelKind::Region) => 8.0,
        Err(LabelKind::Water) => 6.0,
    }
}

/// A town on the map.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Town {
    /// Where it is on the map ([`super::project`]).
    pub x: f64,
    pub y: f64,
    pub size: TownSize,
    /// The level its dot shows from.
    pub dot_from: u8,
    /// The level its name shows from: [`NEVER`], or its dot's or a later
    /// one.
    pub name_from: u8,
    /// Which place of the index it is.
    record: u32,
}

/// The name of an area on the map, written centred on its point.
#[derive(Debug, Clone, PartialEq)]
pub struct Area {
    /// Where its middle is on the map ([`super::project`]).
    pub x: f64,
    pub y: f64,
    pub kind: LabelKind,
    /// The level it shows from, and the level it no longer shows from.
    pub from: u8,
    pub until: u8,
    pub name: String,
}

impl Area {
    /// Whether it is written at a level.
    pub fn shows_at(&self, level: u8) -> bool {
        self.from <= level && level < self.until
    }
}

/// The room a town's dot takes on each side of its point: no dot shows
/// within 9 pixels of a larger town's.
const DOT_ROOM: f32 = 4.5;

/// The closest level: what has no room at zoom 12, closer than the map
/// goes, never shows.
const LAST_LEVEL: u8 = 24;

/// The side of the squares the towns of a level are filed in, in pixels
/// at that level: about a view, so that a view, at that level or a closer
/// one, takes the towns of a few squares only.
const SQUARE: f64 = 1024.0;

/// The side of the squares of a level, on the map ([`super::project`]).
fn square_side(level: u8) -> f64 {
    SQUARE / world_pixels(f64::from(level) / 2.0)
}

/// The square of a level a point of the map is in.
fn square_at(level: u8, (x, y): (f64, f64)) -> (u8, i32, i32) {
    let side = square_side(level);
    (level, (x / side).floor() as i32, (y / side).floor() as i32)
}

/// The first level a town of `population` may show at: a view a
/// thousand kilometres across shows the towns of 100,000 people, one of
/// 300 km those of 15,000, and one of 100 km them all.
fn first_level(population: u32) -> u8 {
    match population {
        5_000_000.. => 2,
        1_000_000.. => 6,
        300_000.. => 9,
        100_000.. => 11,
        40_000.. => 13,
        15_000.. => 15,
        5_000.. => 17,
        _ => 18,
    }
}

/// What the map writes, each with the levels it shows from. Made once,
/// from the place index and the map's labels (a few hundred
/// milliseconds: not on the interface's thread).
#[derive(Debug)]
pub struct Names {
    places: Arc<Places>,
    /// By the level their dot shows from, then by square ([`square_at`]),
    /// then the largest first.
    towns: Vec<Town>,
    /// The towns of each square of each level.
    squares: HashMap<(u8, i32, i32), Range<u32>>,
    areas: Vec<Area>,
}

impl Names {
    /// The towns of `places` and the names of `labels`, served in this
    /// order: the countries, the towns, the largest first, the regions,
    /// then the lakes, each kind in the labels' order.
    pub fn new(places: Arc<Places>, labels: &[Label]) -> Self {
        let mut largest_first: Vec<u32> = (0..places.records.len() as u32).collect();
        largest_first.sort_by_key(|&index| {
            (
                std::cmp::Reverse(places.records[index as usize].population),
                index,
            )
        });
        let mut towns: Vec<Town> = Vec::with_capacity(largest_first.len());
        let mut town_marks: Vec<Mark> = Vec::with_capacity(largest_first.len());
        for index in largest_first {
            let record = &places.records[index as usize];
            let [x, y, z] = record.point.map(f64::from);
            let (x, y) = project(
                z.clamp(-1.0, 1.0).asin().to_degrees(),
                y.atan2(x).to_degrees(),
            );
            let size = TownSize::of(record.population);
            let characters = places.strings.get(record.name).chars().count();
            towns.push(Town {
                x,
                y,
                size,
                dot_from: NEVER,
                name_from: NEVER,
                record: index,
            });
            town_marks.push(Mark {
                x,
                y,
                from: first_level(record.population),
                until: NEVER,
                dot: DOT_ROOM,
                name: characters as f32 * character_width(Ok(size)),
            });
        }
        let of_kind = |kind: LabelKind| {
            labels
                .iter()
                .filter(move |label| label.kind == kind)
                .map(move |label| Area {
                    x: f64::from(label.x) / GRID,
                    y: f64::from(label.y) / GRID,
                    kind,
                    from: label.from,
                    until: label.until,
                    name: label.name.clone(),
                })
        };
        let countries: Vec<Area> = of_kind(LabelKind::Country).collect();
        let others: Vec<Area> = of_kind(LabelKind::Region)
            .chain(of_kind(LabelKind::Water))
            .collect();
        let area_mark = |area: &Area| Mark {
            x: area.x,
            y: area.y,
            from: area.from,
            until: area.until,
            dot: 0.0,
            name: area.name.chars().count() as f32 * character_width(Err(area.kind)),
        };
        let marks: Vec<Mark> = countries
            .iter()
            .map(area_mark)
            .chain(town_marks)
            .chain(others.iter().map(area_mark))
            .collect();
        let mut levels = thin(&marks, LAST_LEVEL).into_iter();
        let mut areas: Vec<Area> = Vec::with_capacity(countries.len() + others.len());
        let mut place_area = |mut area: Area, (from, _): (u8, u8)| {
            if from != NEVER {
                area.from = from;
                areas.push(area);
            }
        };
        for (area, shown) in countries.into_iter().zip(levels.by_ref()) {
            place_area(area, shown);
        }
        for (town, (dot_from, name_from)) in towns.iter_mut().zip(levels.by_ref()) {
            town.dot_from = dot_from;
            town.name_from = name_from;
        }
        for (area, shown) in others.into_iter().zip(levels) {
            place_area(area, shown);
        }
        towns.retain(|town| town.dot_from != NEVER);
        towns.sort_by_key(|town| square_at(town.dot_from, (town.x, town.y)));
        let mut squares: HashMap<_, Range<u32>> = HashMap::new();
        for (index, town) in towns.iter().enumerate() {
            let index = index as u32;
            squares
                .entry(square_at(town.dot_from, (town.x, town.y)))
                .or_insert(index..index)
                .end = index + 1;
        }
        Self {
            places,
            towns,
            squares,
            areas,
        }
    }

    /// The index the towns come from.
    pub fn places(&self) -> &Places {
        &self.places
    }

    /// The towns whose dot shows at a level in a part of the map (left,
    /// top, right, bottom, as [`super::project`] gives them), and some
    /// around it, those of wider views first. Each comes with its number,
    /// the same at every level.
    pub fn towns_within(
        &self,
        level: u8,
        [left, top, right, bottom]: [f64; 4],
    ) -> impl Iterator<Item = (u32, &Town)> {
        (0..=level.min(LAST_LEVEL))
            .flat_map(move |from| {
                let (_, first_column, first_row) = square_at(from, (left, top));
                let (_, last_column, last_row) = square_at(from, (right, bottom));
                (first_row..=last_row).flat_map(move |row| {
                    (first_column..=last_column).map(move |column| (from, column, row))
                })
            })
            .filter_map(|square| self.squares.get(&square))
            .flat_map(|towns| {
                towns
                    .clone()
                    .map(|index| (index, &self.towns[index as usize]))
            })
    }

    /// A town's name.
    pub fn town_name(&self, town: &Town) -> &str {
        self.places
            .strings
            .get(self.places.records[town.record as usize].name)
    }

    /// The names of areas that show at some level.
    pub fn areas(&self) -> &[Area] {
        &self.areas
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::map::HEIGHT;
    use crate::{Entry, build_index};

    fn mark(x: f64, from: u8, dot: f32, name: f32) -> Mark {
        Mark {
            x,
            y: 0.4,
            from,
            until: NEVER,
            dot,
            name,
        }
    }

    #[test]
    fn a_level_is_half_a_zoom() {
        assert_eq!(level_at(0.0), 0);
        assert_eq!(level_at(5.4), 10);
        assert_eq!(level_at(5.5), 11);
        assert_eq!(level_at(-3.0), 0);
        assert_eq!(level_at(1000.0), NEVER - 1);
    }

    #[test]
    fn the_most_important_shows_first_and_the_others_once_they_have_room() {
        // Two towns 20 pixels apart at level 8 (the world is then 4,096
        // pixels wide), and a third far from both.
        let apart = 20.0 / 4096.0;
        let marks = [
            mark(0.5, 4, 4.5, 30.0),
            mark(0.5 + apart, 4, 4.5, 30.0),
            mark(0.9, 10, 4.5, 30.0),
        ];
        let levels = thin(&marks, 24);
        // The first shows at once, dot and name.
        assert_eq!(levels[0], (4, 4));
        // The second's dot is under the first's name until they are 34.5
        // pixels apart, the name's reach: at level 10, twice as far
        // apart. Its own name has room at once.
        assert_eq!(levels[1], (10, 10));
        // The third waits for its own first level, with all the room.
        assert_eq!(levels[2], (10, 10));
    }

    #[test]
    fn a_name_waits_for_room_beside_a_dot_already_shown() {
        // A dot shown since level 4 is, at level 10, 24 pixels to the
        // right of a mark that may show only then: that one's dot has
        // room, its name not until the dot is beyond it, 49 pixels away.
        let apart = 12.0 / 4096.0;
        let marks = [mark(0.5, 10, 4.5, 40.0), mark(0.5 + apart, 4, 4.5, 0.0)];
        let levels = thin(&marks, 24);
        assert_eq!(levels, [(10, 13), (4, 4)]);
        // What shows keeps showing: no two boxes meet at any later level.
        for level in 4..=24 {
            let scale = world_pixels(f64::from(level) / 2.0);
            let mut taken = Taken::default();
            for (mark, shown) in marks.iter().zip(&levels) {
                let (dot, name) = boxes(mark, scale);
                for (rect, from) in [(dot, shown.0), (name, shown.1)] {
                    if from <= level && rect[0] < rect[2] {
                        assert!(taken.is_free(&rect), "level {level}");
                        taken.take(rect);
                    }
                }
            }
        }
    }

    #[test]
    fn names_alone_are_centred_and_what_never_has_room_never_shows() {
        let marks = [mark(0.5, 6, 0.0, 50.0), mark(0.5, 6, 0.0, 50.0)];
        assert_eq!(thin(&marks, 24), [(6, 6), (NEVER, NEVER)]);
        assert!(thin(&[], 24).is_empty());
    }

    #[test]
    fn what_no_longer_shows_leaves_its_room() {
        // A name until level 8, and another on it from level 6: that one
        // shows once the first is gone. A third past its last level never
        // shows.
        let mut first = mark(0.5, 6, 0.0, 50.0);
        first.until = 8;
        let mut late = mark(0.5, 6, 0.0, 50.0);
        late.until = 7;
        let marks = [first, mark(0.5, 6, 0.0, 50.0), late];
        assert_eq!(thin(&marks, 24), [(6, 6), (8, 8), (NEVER, NEVER)]);
    }

    #[test]
    fn towns_and_the_names_of_areas_share_the_room() {
        let entry = |name: &str, latitude: f64, longitude: f64, population: u32| Entry {
            latitude,
            longitude,
            name: name.to_owned(),
            region: None,
            country: "Country".to_owned(),
            population,
        };
        let places = Places::from_bytes(&build_index(&[
            entry("Hamlet", 46.44, 6.92, 900),
            entry("Capital", 46.43, 6.91, 2_000_000),
            entry("Town", 10.0, 10.0, 20_000),
            // On the capital itself: it never has room.
            entry("Twin", 46.43, 6.91, 10),
        ]))
        .expect("an index");
        let label = |name: &str, kind: LabelKind, (latitude, longitude), from, until| {
            let (x, y) = project(latitude, longitude);
            Label {
                x: (x * GRID) as u32,
                y: (y * GRID) as u32,
                kind,
                from,
                until,
                name: name.to_owned(),
            }
        };
        let labels = [
            // On the town: the country's name comes first, until level 16.
            label("Land", LabelKind::Country, (10.0, 10.0), 4, 16),
            // 3 km east of the capital: the capital and its name come
            // first.
            label("Shire", LabelKind::Region, (46.43, 6.95), 12, NEVER),
        ];
        let names = Names::new(Arc::new(places), &labels);
        let everywhere = [0.0, 0.0, 1.0, HEIGHT];
        let towns = |level: u8| -> Vec<&str> {
            names
                .towns_within(level, everywhere)
                .map(|(_, town)| names.town_name(town))
                .collect()
        };
        assert!(towns(5).is_empty());
        assert_eq!(towns(6), ["Capital"]);
        // The town waits for the country's name to be gone.
        assert_eq!(towns(15), ["Capital"]);
        assert_eq!(towns(16), ["Capital", "Town"]);
        // The hamlet is 1.3 km from the capital: under its name until
        // close.
        assert_eq!(towns(24), ["Capital", "Town", "Hamlet"]);
        let (number, capital) = names.towns_within(6, everywhere).next().expect("a town");
        assert_eq!(
            names
                .towns_within(24, everywhere)
                .next()
                .map(|(first, _)| first),
            Some(number)
        );
        assert_eq!(capital.size, TownSize::City);
        assert_eq!(capital.name_from, 6);
        let (x, y) = project(46.43, 6.91);
        assert!((capital.x - x).abs() < 1e-6 && (capital.y - y).abs() < 1e-6);
        assert_eq!(names.places().len(), 4);
        // Around the town, the town, and some of a wide view's square;
        // far from them all, none.
        let near = |(x, y): (f64, f64)| -> Vec<&str> {
            names
                .towns_within(24, [x - 0.001, y - 0.001, x + 0.001, y + 0.001])
                .map(|(_, town)| names.town_name(town))
                .collect()
        };
        assert!(near(project(10.0, 10.0)).contains(&"Town"));
        assert!(near(project(-40.0, -120.0)).is_empty());
        // The country shows from its first level to its last; the region's
        // name once the capital's is clear of it.
        let area = |name: &str| names.areas().iter().find(|area| area.name == name);
        let land = area("Land").expect("the country");
        assert!(!land.shows_at(3) && land.shows_at(4) && !land.shows_at(16));
        let shire = area("Shire").expect("the region");
        assert!(shire.from > 12 && shire.shows_at(24));
    }
}
