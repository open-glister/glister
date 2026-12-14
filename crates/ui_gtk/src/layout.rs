// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Where every section header and thumbnail of the timeline goes, as pure
//! geometry: no GTK, so it is tested on its own.
//!
//! The timeline is a column of rows: a header row opens each month, or
//! each import, then rows of tiles follow. A layout depends only on the
//! items, the width, the tile size and the style, so the view rebuilds it
//! whenever one of them changes. Building it is linear in the number of items and keeps
//! one small record per row, not per tile: a row's tiles are placed when
//! it scrolls into view.

use std::ops::Range;

use crate::source::{ImportBatch, MediaKind, TimelineItem};

/// How tiles show their picture.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TileStyle {
    /// Cropped to fill a square.
    #[default]
    Square,
    /// The whole picture at its own aspect ratio, centred in a square cell.
    Whole,
    /// Justified rows of whole pictures that fill the width.
    Mosaic,
}

/// Space between two tiles, and between two rows of tiles.
pub const TILE_GAP: f32 = 3.0;

/// The height of a month header row, its spacing included.
pub const HEADER_HEIGHT: f32 = 46.0;

/// The tallest a justified mosaic row gets, relative to the tile size,
/// before it takes one picture fewer.
const MOSAIC_MAX_STRETCH: f32 = 1.6;

/// What a section gathers, which its header names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SectionKey {
    Month {
        year: i32,
        month: u32,
    },
    Import(ImportBatch),
    /// Every item, largest file first.
    Largest,
    /// Every item, the most alike first.
    MostAlike,
}

/// The items of one month, or of one import: a run of consecutive items,
/// as the items are sorted by it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Section {
    pub key: SectionKey,
    /// Index of the section's first item.
    pub first: u32,
    pub len: u32,
    pub videos: u32,
}

impl Section {
    pub fn items(&self) -> Range<u32> {
        self.first..self.first + self.len
    }

    pub fn photos(&self) -> u32 {
        self.len - self.videos
    }
}

/// How a view gathers its items into sections.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Grouping {
    /// By the month of their capture time: the timeline's.
    #[default]
    Month,
    /// By the import that brought them in.
    Import,
    /// All in one section, in the order given: largest file first.
    Largest,
    /// All in one section, in the order given: the most alike first.
    MostAlike,
}

impl Grouping {
    fn key(self, item: &TimelineItem) -> SectionKey {
        match self {
            Grouping::Month => {
                let date = item.captured_at.civil();
                SectionKey::Month {
                    year: date.year,
                    month: date.month,
                }
            }
            Grouping::Import => SectionKey::Import(item.import),
            Grouping::Largest => SectionKey::Largest,
            Grouping::MostAlike => SectionKey::MostAlike,
        }
    }

    /// The sections of `items`, in their order: each run of items with
    /// the same month, or import, is one.
    pub fn sections(self, items: &[TimelineItem]) -> Vec<Section> {
        let mut sections: Vec<Section> = Vec::new();
        for (index, item) in items.iter().enumerate() {
            let key = self.key(item);
            let is_video = matches!(item.kind, MediaKind::Video { .. });
            match sections.last_mut() {
                Some(section) if section.key == key => {
                    section.len += 1;
                    section.videos += u32::from(is_video);
                }
                _ => sections.push(Section {
                    key,
                    first: index as u32,
                    len: 1,
                    videos: u32::from(is_video),
                }),
            }
        }
        sections
    }
}

/// What a layout is built for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LayoutParams {
    /// The width the tiles fill.
    pub width: f32,
    /// The smallest edge of a square cell, or the height of a mosaic row.
    pub tile_size: f32,
    pub style: TileStyle,
    /// Empty space above the first row: the frosted header covers it.
    pub top_inset: f32,
    /// Empty space below the last row.
    pub bottom_inset: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowKind {
    Header,
    Tiles,
}

/// One row of the timeline.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Row {
    pub y: f32,
    pub height: f32,
    pub kind: RowKind,
    pub section: u32,
    /// The first item of the row; a header's is its month's first item.
    pub first: u32,
    /// How many tiles the row holds; none for a header.
    pub count: u32,
}

/// A step of the keyboard from one tile to another.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Left,
    Right,
    Up,
    Down,
    PageUp,
    PageDown,
    First,
    Last,
}

/// A rectangle in timeline coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Rect {
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.x + self.width && y >= self.y && y < self.y + self.height
    }

    /// Whether the two overlap.
    pub fn intersects(&self, other: &Rect) -> bool {
        self.x < other.x + other.width
            && other.x < self.x + self.width
            && self.y < other.y + other.height
            && other.y < self.y + self.height
    }

    /// The rectangle with corners `a` and `b`, in any order.
    pub fn from_corners(a: (f32, f32), b: (f32, f32)) -> Rect {
        Rect {
            x: a.0.min(b.0),
            y: a.1.min(b.1),
            width: (a.0 - b.0).abs(),
            height: (a.1 - b.1).abs(),
        }
    }

    /// The largest rectangle of `aspect_ratio` centred in this one.
    pub fn contain(&self, aspect_ratio: f32) -> Rect {
        let (width, height) = if aspect_ratio >= self.width / self.height {
            (self.width, self.width / aspect_ratio)
        } else {
            (self.height * aspect_ratio, self.height)
        };
        Rect {
            x: self.x + (self.width - width) / 2.0,
            y: self.y + (self.height - height) / 2.0,
            width,
            height,
        }
    }
}

/// A position in the timeline that survives a new layout: a row, named by
/// its month or its first item, and how far into it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Anchor {
    section: u32,
    /// The item whose tile row holds the position; `None` for the header.
    item: Option<u32>,
    /// How far down the row, as a fraction of its height.
    into: f32,
}

impl Anchor {
    /// The item that names the anchor's row: its first item, or for a month
    /// header, the month's first item.
    pub fn item_index(&self, sections: &[Section]) -> u32 {
        self.item.unwrap_or_else(|| {
            sections
                .get(self.section as usize)
                .map_or(0, |section| section.first)
        })
    }

    /// The same position, once the item that names its row is at `index`
    /// of new items grouped as `sections`.
    pub fn moved_to(self, index: u32, sections: &[Section]) -> Self {
        let section = sections
            .partition_point(|section| section.first <= index)
            .saturating_sub(1) as u32;
        Self {
            section,
            item: self.item.map(|_| index),
            into: self.into,
        }
    }
}

/// Where the rows of a timeline go.
#[derive(Clone, Debug, PartialEq)]
pub struct Layout {
    params: LayoutParams,
    rows: Vec<Row>,
    /// The width of a square cell; unused by the mosaic.
    cell: f32,
    height: f32,
}

impl Layout {
    /// Lay out `sections`, whose items have the aspect ratios `aspects`.
    pub fn new(sections: &[Section], aspects: &[f32], params: LayoutParams) -> Self {
        let width = params.width.max(1.0);
        let tile_size = params.tile_size.max(1.0);
        let columns = (((width + TILE_GAP) / (tile_size + TILE_GAP)).floor() as u32).max(1);
        let cell = (width - TILE_GAP * (columns - 1) as f32) / columns as f32;
        let mut rows = Vec::new();
        let mut y = params.top_inset;
        for (index, section) in sections.iter().enumerate() {
            let section_index = index as u32;
            rows.push(Row {
                y,
                height: HEADER_HEIGHT,
                kind: RowKind::Header,
                section: section_index,
                first: section.first,
                count: 0,
            });
            y += HEADER_HEIGHT;
            let mut push_tiles = |first: u32, count: u32, height: f32| {
                rows.push(Row {
                    y,
                    height,
                    kind: RowKind::Tiles,
                    section: section_index,
                    first,
                    count,
                });
                y += height + TILE_GAP;
            };
            match params.style {
                TileStyle::Square | TileStyle::Whole => {
                    for first in section.items().step_by(columns as usize) {
                        let count = columns.min(section.first + section.len - first);
                        push_tiles(first, count, cell);
                    }
                }
                TileStyle::Mosaic => {
                    for (first, count, height) in justify(
                        &aspects[section.first as usize..(section.first + section.len) as usize],
                        width,
                        tile_size,
                    ) {
                        push_tiles(section.first + first, count, height);
                    }
                }
            }
        }
        Self {
            params,
            rows,
            cell,
            height: y + params.bottom_inset,
        }
    }

    pub fn params(&self) -> LayoutParams {
        self.params
    }

    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    /// The height of the whole timeline.
    pub fn height(&self) -> f32 {
        self.height
    }

    /// The rows that overlap the band from `top` to `bottom`.
    pub fn rows_between(&self, top: f32, bottom: f32) -> Range<usize> {
        let start = self.rows.partition_point(|row| row.y + row.height <= top);
        let end = self.rows.partition_point(|row| row.y < bottom);
        start..end.max(start)
    }

    /// The index of the row at height `y`, or of the nearest one.
    fn row_index_at(&self, y: f32) -> Option<usize> {
        if self.rows.is_empty() {
            return None;
        }
        Some(
            self.rows
                .partition_point(|row| row.y <= y)
                .saturating_sub(1),
        )
    }

    /// The items of a tile row and where their tiles go.
    pub fn tiles<'a>(
        &self,
        row: &Row,
        aspects: &'a [f32],
    ) -> impl Iterator<Item = (u32, Rect)> + 'a {
        let style = self.params.style;
        let cell = self.cell;
        let row = *row;
        let mut x = 0.0;
        (row.first..row.first + row.count).map(move |item| {
            let width = match style {
                TileStyle::Square | TileStyle::Whole => cell,
                TileStyle::Mosaic => aspects[item as usize] * row.height,
            };
            let rect = Rect {
                x,
                y: row.y,
                width,
                height: row.height,
            };
            x += width + TILE_GAP;
            (item, rect)
        })
    }

    /// The item whose tile is at (`x`, `y`), and that tile.
    pub fn item_at(&self, x: f32, y: f32, aspects: &[f32]) -> Option<(u32, Rect)> {
        let row = &self.rows[self.row_index_at(y)?];
        if row.kind != RowKind::Tiles {
            return None;
        }
        self.tiles(row, aspects)
            .find(|(_, rect)| rect.contains(x, y))
    }

    /// The item a `step` from the item `from` lands on, in a view `page`
    /// high. Left and right follow the items' order, across rows and
    /// months. Up, down and a page go to the tile nearest above or below,
    /// a page as far as `page` reaches and at least one row away; with no
    /// row that way, the item stays.
    pub fn step_from(&self, from: u32, step: Step, page: f32, aspects: &[f32]) -> Option<u32> {
        let last = self
            .rows
            .last()
            .map(|row| row.first + row.count)?
            .checked_sub(1)?;
        let forward = match step {
            Step::Left => return Some(from.saturating_sub(1)),
            Step::Right => return Some((from + 1).min(last)),
            Step::First => return Some(0),
            Step::Last => return Some(last),
            Step::Up | Step::PageUp => false,
            Step::Down | Step::PageDown => true,
        };
        // The last row starting at or before the item: its tile row, as a
        // month's header shares its first item.
        let current = self
            .rows
            .partition_point(|row| row.first <= from)
            .checked_sub(1)?;
        let row = &self.rows[current];
        let is_tiles = |index: &usize| self.rows[*index].kind == RowKind::Tiles;
        let next = if forward {
            (current + 1..self.rows.len()).find(is_tiles)
        } else {
            (0..current).rev().find(is_tiles)
        };
        let Some(next) = next else {
            return Some(from);
        };
        let target = match step {
            Step::PageDown => {
                // The furthest tile row within a page.
                let landed = self.row_index_at(row.y + page)?;
                (next..=landed).rev().find(is_tiles).unwrap_or(next)
            }
            Step::PageUp => {
                let landed = self.rows.partition_point(|above| above.y < row.y - page);
                (landed..=next).find(is_tiles).unwrap_or(next)
            }
            _ => next,
        };
        let middle = |rect: Rect| rect.x + rect.width / 2.0;
        let x = self
            .tiles(row, aspects)
            .find(|(item, _)| *item == from)
            .map(|(_, rect)| middle(rect))?;
        self.tiles(&self.rows[target], aspects)
            .min_by(|(_, a), (_, b)| (middle(*a) - x).abs().total_cmp(&(middle(*b) - x).abs()))
            .map(|(item, _)| item)
    }

    /// The items whose tiles `band` touches, in order.
    pub fn items_in<'a>(
        &'a self,
        band: Rect,
        aspects: &'a [f32],
    ) -> impl Iterator<Item = u32> + 'a {
        self.rows[self.rows_between(band.y, band.y + band.height)]
            .iter()
            .filter(|row| row.kind == RowKind::Tiles)
            .flat_map(move |row| self.tiles(row, aspects))
            .filter(move |(_, rect)| rect.intersects(&band))
            .map(|(item, _)| item)
    }

    /// The month whose header row is at height `y`, if one is.
    pub fn header_at(&self, y: f32) -> Option<u32> {
        let row = &self.rows[self.row_index_at(y)?];
        (row.kind == RowKind::Header && y >= row.y && y < row.y + row.height).then_some(row.section)
    }

    /// The month shown at height `y`.
    pub fn section_at(&self, y: f32) -> Option<u32> {
        self.row_index_at(y).map(|index| self.rows[index].section)
    }

    /// The position at height `y`, to find again in another layout.
    pub fn anchor_at(&self, y: f32) -> Option<Anchor> {
        let row = &self.rows[self.row_index_at(y)?];
        Some(Anchor {
            section: row.section,
            item: (row.kind == RowKind::Tiles).then_some(row.first),
            into: ((y - row.y) / row.height).clamp(0.0, 1.0),
        })
    }

    /// The height of `anchor` in this layout.
    pub fn offset_of(&self, anchor: Anchor) -> f32 {
        let index = match anchor.item {
            Some(item) => self
                .rows
                .partition_point(|row| row.first <= item)
                .saturating_sub(1),
            None => self
                .rows
                .partition_point(|row| row.section < anchor.section),
        };
        self.rows
            .get(index)
            .map_or(0.0, |row| row.y + anchor.into * row.height)
    }

    /// Where each year starts: the scroll offset that brings its first
    /// month's header to the top of the content, below `top_inset`.
    /// Imports mark no year.
    pub fn year_marks(&self, sections: &[Section]) -> Vec<YearMark> {
        let mut marks: Vec<YearMark> = Vec::new();
        for row in self.rows.iter().filter(|row| row.kind == RowKind::Header) {
            let SectionKey::Month { year, .. } = sections[row.section as usize].key else {
                continue;
            };
            if marks.last().is_none_or(|mark| mark.year != year) {
                marks.push(YearMark {
                    year,
                    offset: row.y - self.params.top_inset,
                });
            }
        }
        marks
    }
}

/// Split one month's pictures, of aspect ratios `aspects`, into justified
/// rows `width` wide: (first index, count, row height). Rows are filled
/// greedily; when a picture would overflow the row at `tile_size`, the
/// row either takes it and shrinks, or ends before it and grows, whichever
/// brings its height closer to `tile_size`. The last row keeps the tile
/// size instead of stretching across the width.
fn justify(aspects: &[f32], width: f32, tile_size: f32) -> Vec<(u32, u32, f32)> {
    let height_for = |sum: f32, count: usize| (width - TILE_GAP * (count - 1) as f32) / sum;
    let mut rows = Vec::new();
    let mut first = 0;
    let mut sum = 0.0;
    for (index, &aspect) in aspects.iter().enumerate() {
        let count = index - first + 1;
        let natural_width = (sum + aspect) * tile_size + TILE_GAP * (count - 1) as f32;
        if natural_width < width {
            sum += aspect;
            continue;
        }
        let with = height_for(sum + aspect, count);
        let without = (count > 1).then(|| height_for(sum, count - 1));
        match without {
            Some(without)
                if without <= tile_size * MOSAIC_MAX_STRETCH
                    && (without - tile_size).abs() < (tile_size - with).abs() =>
            {
                rows.push((first as u32, (count - 1) as u32, without));
                first = index;
                sum = aspect;
                if aspect * tile_size >= width {
                    rows.push((first as u32, 1, width / aspect));
                    first = index + 1;
                    sum = 0.0;
                }
            }
            _ => {
                rows.push((first as u32, count as u32, with));
                first = index + 1;
                sum = 0.0;
            }
        }
    }
    if first < aspects.len() {
        rows.push((first as u32, (aspects.len() - first) as u32, tile_size));
    }
    rows
}

/// Where a year starts on the timeline.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct YearMark {
    pub year: i32,
    /// The scroll offset that shows the year's first month at the top.
    pub offset: f32,
}

/// The scroll offset at `fraction` of the way down a timeline that
/// scrolls by up to `max_offset`.
pub fn offset_for_fraction(fraction: f32, max_offset: f32) -> f32 {
    fraction.clamp(0.0, 1.0) * max_offset.max(0.0)
}

/// How far down a timeline that scrolls by up to `max_offset` the scroll
/// offset `offset` is, from 0 to 1.
pub fn fraction_for_offset(offset: f32, max_offset: f32) -> f32 {
    if max_offset <= 0.0 {
        0.0
    } else {
        (offset / max_offset).clamp(0.0, 1.0)
    }
}

/// The indices of the labels at `positions`, sorted top to bottom, that
/// can be shown at least `min_gap` apart: each is kept if it clears the
/// last one kept.
pub fn spaced_labels(positions: &[f32], min_gap: f32) -> Vec<usize> {
    let mut kept: Vec<usize> = Vec::new();
    for (index, &position) in positions.iter().enumerate() {
        if kept
            .last()
            .is_none_or(|&last| position - positions[last] >= min_gap)
        {
            kept.push(index);
        }
    }
    kept
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::source::{CivilDateTime, ItemId, LocalDateTime};

    fn item(year: i32, month: u32, day: u32, aspect_ratio: f32, video: bool) -> TimelineItem {
        TimelineItem {
            id: ItemId(0),
            captured_at: LocalDateTime::from_civil(CivilDateTime {
                year,
                month,
                day,
                hour: 12,
                minute: 0,
                second: 0,
            }),
            aspect_ratio,
            kind: if video {
                MediaKind::Video {
                    duration: Duration::from_secs(42),
                }
            } else {
                MediaKind::Photo
            },
            favourite: false,
            hidden: false,
            dated: true,
            located: false,
            import: ImportBatch(0),
            replaced: false,
        }
    }

    fn params(width: f32, tile_size: f32, style: TileStyle) -> LayoutParams {
        LayoutParams {
            width,
            tile_size,
            style,
            top_inset: 50.0,
            bottom_inset: 20.0,
        }
    }

    fn tile_rows(layout: &Layout) -> Vec<(u32, u32)> {
        layout
            .rows()
            .iter()
            .filter(|row| row.kind == RowKind::Tiles)
            .map(|row| (row.first, row.count))
            .collect()
    }

    #[test]
    fn items_group_into_months_with_their_video_counts() {
        let items = [
            item(2026, 12, 2, 1.0, false),
            item(2026, 12, 1, 1.0, true),
            item(2026, 11, 30, 1.0, false),
            item(2025, 11, 30, 1.0, true),
            item(2025, 11, 1, 1.0, false),
        ];
        let sections = Grouping::Month.sections(&items);
        let summary: Vec<_> = sections
            .iter()
            .map(|s| (s.key, s.first, s.len, s.videos))
            .collect();
        let month = |year, month| SectionKey::Month { year, month };
        assert_eq!(
            summary,
            [
                (month(2026, 12), 0, 2, 1),
                (month(2026, 11), 2, 1, 0),
                (month(2025, 11), 3, 2, 1)
            ]
        );
        assert_eq!(sections[0].photos(), 1);
    }

    #[test]
    fn square_and_whole_rows_hold_as_many_cells_as_fit() {
        // 10 items in one month, then 3 in the next.
        let mut items = vec![item(2026, 12, 1, 1.5, false); 10];
        items.extend(vec![item(2026, 11, 1, 0.75, false); 3]);
        let sections = Grouping::Month.sections(&items);
        let aspects: Vec<f32> = items.iter().map(|i| i.aspect_ratio).collect();
        // 4 cells of 100 and 3 gaps need 409 px; 420 px holds 4 cells.
        for style in [TileStyle::Square, TileStyle::Whole] {
            let layout = Layout::new(&sections, &aspects, params(420.0, 100.0, style));
            assert_eq!(tile_rows(&layout), [(0, 4), (4, 4), (8, 2), (10, 3)]);
            let row = layout.rows()[1];
            let tiles: Vec<_> = layout.tiles(&row, &aspects).collect();
            // The cells stretch to fill the width exactly.
            let cell = (420.0 - 3.0 * TILE_GAP) / 4.0;
            assert_eq!(tiles[0].1.width, cell);
            assert_eq!(row.height, cell);
            assert!((tiles[3].1.x + tiles[3].1.width - 420.0).abs() < 1e-3);
        }
        // Too narrow for one cell: still one column.
        let layout = Layout::new(&sections, &aspects, params(50.0, 100.0, TileStyle::Square));
        assert_eq!(tile_rows(&layout).len(), 13);
    }

    #[test]
    fn rows_stack_below_the_inset_with_headers_between_months() {
        let items = vec![item(2026, 12, 1, 1.0, false), item(2026, 11, 1, 1.0, false)];
        let sections = Grouping::Month.sections(&items);
        let layout = Layout::new(
            &sections,
            &[1.0, 1.0],
            params(100.0, 100.0, TileStyle::Square),
        );
        let rows: Vec<_> = layout.rows().iter().map(|r| (r.kind, r.y)).collect();
        assert_eq!(
            rows,
            [
                (RowKind::Header, 50.0),
                (RowKind::Tiles, 96.0),
                (RowKind::Header, 199.0),
                (RowKind::Tiles, 245.0),
            ]
        );
        assert_eq!(layout.height(), 245.0 + 100.0 + TILE_GAP + 20.0);
    }

    #[test]
    fn justified_rows_fill_the_width_exactly() {
        let aspects = [1.5, 0.75, 1.0, 1.78, 1.33, 0.56, 1.5, 1.5, 1.0, 0.75, 1.33];
        let rows = justify(&aspects, 600.0, 120.0);
        let (last, full) = rows.split_last().expect("rows");
        for &(first, count, height) in full {
            let range = first as usize..(first + count) as usize;
            let widths: f32 = aspects[range].iter().map(|a| a * height).sum();
            let filled = widths + TILE_GAP * (count - 1) as f32;
            assert!((filled - 600.0).abs() < 1e-3, "row fills {filled}");
            assert!(height > 120.0 * 0.5 && height <= 120.0 * MOSAIC_MAX_STRETCH);
        }
        // Every picture is placed once, in order, and the last row keeps
        // the tile size.
        let placed: u32 = rows.iter().map(|row| row.1).sum();
        assert_eq!(placed, aspects.len() as u32);
        assert_eq!(last.2, 120.0);
        for pair in rows.windows(2) {
            assert_eq!(pair[0].0 + pair[0].1, pair[1].0);
        }
    }

    #[test]
    fn justification_picks_the_height_closer_to_the_tile_size() {
        // At 100 px, three squares and gaps need 306 px. In 250 px, taking
        // the third square makes the row 81 px; ending before it makes
        // two squares 123.5 px. 81 is closer to 100.
        assert_eq!(
            justify(&[1.0, 1.0, 1.0], 250.0, 100.0)[0],
            (0, 3, (250.0 - 6.0) / 3.0)
        );
        // In 290 px: 94.7 px with it, 143.5 px without. With it.
        assert_eq!(justify(&[1.0, 1.0, 1.0], 290.0, 100.0)[0].1, 3);
        // In 230 px: 74.7 px with it, 113.5 px without. Without it.
        let rows = justify(&[1.0, 1.0, 1.0], 230.0, 100.0);
        assert_eq!(rows[0], (0, 2, (230.0 - 3.0) / 2.0));
        assert_eq!(rows[1], (2, 1, 100.0));
    }

    #[test]
    fn a_panorama_shrinks_its_row_rather_than_stretch_a_lone_picture() {
        // Ending the row before the panorama would blow one square up to
        // 400 px; the row takes the panorama and shrinks instead.
        let rows = justify(&[1.0, 8.0, 1.0], 400.0, 100.0);
        assert_eq!(rows, [(0, 2, (400.0 - 3.0) / 9.0), (2, 1, 100.0)]);
        // A panorama that starts a row is alone in it.
        let rows = justify(&[1.0, 1.0, 1.0, 9.0], 330.0, 100.0);
        assert_eq!(rows, [(0, 3, (330.0 - 6.0) / 3.0), (3, 1, 330.0 / 9.0)]);
    }

    #[test]
    fn mosaic_rows_restart_at_each_month() {
        let mut items = vec![item(2026, 12, 1, 1.0, false); 5];
        items.extend(vec![item(2026, 11, 1, 1.0, false); 5]);
        let sections = Grouping::Month.sections(&items);
        let aspects = vec![1.0; 10];
        let layout = Layout::new(&sections, &aspects, params(320.0, 100.0, TileStyle::Mosaic));
        // Three squares per row; each month ends with its own short row.
        assert_eq!(tile_rows(&layout), [(0, 3), (3, 2), (5, 3), (8, 2)]);
    }

    #[test]
    fn hit_testing_finds_the_tile_under_the_pointer() {
        let items = vec![item(2026, 12, 1, 1.0, false); 6];
        let sections = Grouping::Month.sections(&items);
        let aspects = vec![1.0; 6];
        let layout = Layout::new(&sections, &aspects, params(306.0, 100.0, TileStyle::Square));
        let tile_top = 50.0 + HEADER_HEIGHT;
        assert_eq!(
            layout
                .item_at(150.0, tile_top + 10.0, &aspects)
                .map(|t| t.0),
            Some(1)
        );
        assert_eq!(
            layout
                .item_at(250.0, tile_top + 110.0, &aspects)
                .map(|t| t.0),
            Some(5)
        );
        // The gap between tiles, and the header, hold no tile.
        assert_eq!(layout.item_at(101.5, tile_top + 10.0, &aspects), None);
        assert_eq!(layout.item_at(10.0, 60.0, &aspects), None);
    }

    #[test]
    fn keyboard_steps_follow_the_order_and_the_rows() {
        // Two months: 7 squares then 5, in rows of 3 cells of 100.
        let mut items = vec![item(2026, 12, 1, 1.0, false); 7];
        items.extend(vec![item(2026, 11, 1, 1.0, false); 5]);
        let sections = Grouping::Month.sections(&items);
        let aspects = vec![1.0; 12];
        for style in [TileStyle::Square, TileStyle::Whole, TileStyle::Mosaic] {
            let layout = Layout::new(&sections, &aspects, params(306.0, 100.0, style));
            assert_eq!(
                tile_rows(&layout),
                [(0, 3), (3, 3), (6, 1), (7, 3), (10, 2)]
            );
            let step = |from, step| layout.step_from(from, step, 250.0, &aspects);
            // Left and right, across rows and months, stopping at the ends.
            assert_eq!(step(2, Step::Right), Some(3));
            assert_eq!(step(7, Step::Left), Some(6));
            assert_eq!(step(0, Step::Left), Some(0));
            assert_eq!(step(11, Step::Right), Some(11));
            assert_eq!(step(5, Step::First), Some(0));
            assert_eq!(step(5, Step::Last), Some(11));
            // Up and down keep the column, or take the nearest tile of a
            // shorter row, across a month's header.
            assert_eq!(step(1, Step::Down), Some(4));
            assert_eq!(step(5, Step::Down), Some(6));
            assert_eq!(step(6, Step::Down), Some(7));
            assert_eq!(step(9, Step::Down), Some(11));
            assert_eq!(step(8, Step::Up), Some(6));
            assert_eq!(step(4, Step::Up), Some(1));
            // No row that way: it stays.
            assert_eq!(step(1, Step::Up), Some(1));
            assert_eq!(step(10, Step::Down), Some(10));
            assert_eq!(step(1, Step::PageUp), Some(1));
            assert_eq!(step(10, Step::PageDown), Some(10));
            // A page of 250 is two rows, or one and a month's header; the
            // ends stop it.
            assert_eq!(step(1, Step::PageDown), Some(6));
            assert_eq!(step(4, Step::PageDown), Some(6));
            assert_eq!(step(8, Step::PageDown), Some(11));
            assert_eq!(step(11, Step::PageUp), Some(8));
            assert_eq!(step(5, Step::PageUp), Some(2));
            // A page smaller than a row still moves by one.
            assert_eq!(layout.step_from(1, Step::PageDown, 10.0, &aspects), Some(4));
            assert_eq!(layout.step_from(4, Step::PageUp, 10.0, &aspects), Some(1));
        }
        let empty = Layout::new(&[], &[], params(306.0, 100.0, TileStyle::Square));
        assert_eq!(empty.step_from(0, Step::Right, 250.0, &[]), None);
    }

    #[test]
    fn a_rubber_band_touches_the_tiles_it_crosses_in_every_style() {
        // Two months of 6 squares, in rows of 3 cells of 100.
        let mut items = vec![item(2026, 12, 1, 1.0, false); 6];
        items.extend(vec![item(2026, 11, 1, 1.0, false); 6]);
        let sections = Grouping::Month.sections(&items);
        let aspects = vec![1.0; 12];
        for style in [TileStyle::Square, TileStyle::Whole, TileStyle::Mosaic] {
            let layout = Layout::new(&sections, &aspects, params(306.0, 100.0, style));
            let first = 50.0 + HEADER_HEIGHT;
            let band = |a: (f32, f32), b: (f32, f32)| {
                layout
                    .items_in(Rect::from_corners(a, b), &aspects)
                    .collect::<Vec<_>>()
            };
            // Within one tile, dragged either way.
            assert_eq!(band((10.0, first + 10.0), (20.0, first + 20.0)), [0]);
            assert_eq!(band((20.0, first + 20.0), (10.0, first + 10.0)), [0]);
            // From the middle of the first row's second tile to the
            // second row's third: a rectangle, not a reading-order range.
            assert_eq!(
                band((150.0, first + 50.0), (250.0, first + 150.0)),
                [1, 2, 4, 5],
                "{style:?}"
            );
            // In the gap between tiles, none; across the next month's
            // header, both months' rows.
            assert!(band((101.0, first + 10.0), (102.5, first + 20.0)).is_empty());
            let second = layout.rows()[4].y;
            assert_eq!(
                band((10.0, first + 150.0), (10.0, second + 10.0)),
                [3, 6],
                "{style:?}"
            );
        }
    }

    #[test]
    fn a_click_on_a_header_row_finds_its_month() {
        let mut items = vec![item(2026, 12, 1, 1.0, false); 4];
        items.extend(vec![item(2026, 11, 1, 1.0, false); 4]);
        let sections = Grouping::Month.sections(&items);
        let aspects = vec![1.0; 8];
        let layout = Layout::new(&sections, &aspects, params(412.0, 100.0, TileStyle::Square));
        assert_eq!(layout.header_at(50.0 + 10.0), Some(0));
        let november = layout.rows()[2];
        assert_eq!(november.kind, RowKind::Header);
        assert_eq!(layout.header_at(november.y + 1.0), Some(1));
        assert_eq!(sections[1].items(), 4..8);
        // A tile row, and the inset above the first header, are no header.
        assert_eq!(layout.header_at(50.0 + HEADER_HEIGHT + 10.0), None);
        assert_eq!(layout.header_at(10.0), None);
    }

    #[test]
    fn an_anchor_follows_its_item_to_a_new_index() {
        let old_items: Vec<_> = (0..20)
            .map(|index| item(2026, if index < 10 { 12 } else { 11 }, 1, 1.0, false))
            .collect();
        let old_sections = Grouping::Month.sections(&old_items);
        let aspects = vec![1.0; 25];
        let old = Layout::new(
            &old_sections,
            &aspects[..20],
            params(412.0, 100.0, TileStyle::Square),
        );
        // Item 12, November's third, starts the row below the header.
        let row = *old
            .rows()
            .iter()
            .find(|row| row.kind == RowKind::Tiles && row.first == 10)
            .expect("November's first row");
        let anchor = old.anchor_at(row.y + row.height / 4.0).expect("anchor");
        assert_eq!(anchor.item_index(&old_sections), 10);

        // Five newer December items move it to index 15.
        let new_items: Vec<_> = (0..25)
            .map(|index| item(2026, if index < 15 { 12 } else { 11 }, 1, 1.0, false))
            .collect();
        let new_sections = Grouping::Month.sections(&new_items);
        let new = Layout::new(
            &new_sections,
            &aspects,
            params(412.0, 100.0, TileStyle::Square),
        );
        let moved = anchor.moved_to(15, &new_sections);
        let offset = new.offset_of(moved);
        let found = new.rows()[new.row_index_at(offset).expect("row")];

        assert_eq!((found.section, found.first), (1, 15));
        assert!((offset - (found.y + found.height / 4.0)).abs() < 1e-3);
    }

    #[test]
    fn an_anchor_keeps_its_item_in_view_across_layouts() {
        let items = vec![item(2026, 12, 1, 1.0, false); 100];
        let sections = Grouping::Month.sections(&items);
        let aspects = vec![1.0; 100];
        let wide = Layout::new(
            &sections,
            &aspects,
            params(1000.0, 100.0, TileStyle::Square),
        );
        let narrow = Layout::new(&sections, &aspects, params(412.0, 100.0, TileStyle::Square));
        // In the wide layout the sixth row starts with item 45.
        let row = wide.rows()[6];
        assert_eq!(row.first, 45);
        let anchor = wide.anchor_at(row.y + row.height / 2.0).expect("anchor");
        // In the narrow one, item 45's row starts with item 44.
        let offset = narrow.offset_of(anchor);
        let index = narrow.row_index_at(offset).expect("row");
        let found = narrow.rows()[index];
        assert_eq!((found.first, found.count), (44, 4));
        assert!((offset - (found.y + found.height / 2.0)).abs() < 1e-3);
        // A header anchors to the header.
        let header = wide.anchor_at(60.0).expect("anchor");
        assert!((narrow.offset_of(header) - 60.0).abs() < 1e-3);
    }

    #[test]
    fn visible_rows_are_found_by_band() {
        let items = vec![item(2026, 12, 1, 1.0, false); 40];
        let sections = Grouping::Month.sections(&items);
        let aspects = vec![1.0; 40];
        let layout = Layout::new(&sections, &aspects, params(400.0, 100.0, TileStyle::Square));
        let range = layout.rows_between(300.0, 500.0);
        for (index, row) in layout.rows().iter().enumerate() {
            let overlaps = row.y < 500.0 && row.y + row.height > 300.0;
            assert_eq!(range.contains(&index), overlaps, "row {index}");
        }
        assert!(layout.rows_between(1e9, 2e9).is_empty());
    }

    #[test]
    fn items_group_into_imports_which_mark_no_year() {
        let imported = |batch, video| TimelineItem {
            import: ImportBatch(batch),
            ..item(2026, 1, 1, 1.0, video)
        };
        let items = [
            imported(30, false),
            imported(30, true),
            imported(20, false),
            imported(30, false),
        ];

        let sections = Grouping::Import.sections(&items);

        let summary: Vec<_> = sections
            .iter()
            .map(|s| (s.key, s.first, s.len, s.videos))
            .collect();
        let import = |batch| SectionKey::Import(ImportBatch(batch));
        assert_eq!(
            summary,
            [
                (import(30), 0, 2, 1),
                (import(20), 2, 1, 0),
                (import(30), 3, 1, 0)
            ]
        );
        let layout = Layout::new(
            &sections,
            &[1.0; 4],
            params(412.0, 100.0, TileStyle::Square),
        );
        assert!(layout.year_marks(&sections).is_empty());
    }

    #[test]
    fn years_map_to_scroll_offsets_and_back() {
        let mut items = vec![item(2026, 12, 1, 1.0, false); 8];
        items.extend(vec![item(2026, 1, 1, 1.0, false); 4]);
        items.extend(vec![item(2025, 6, 1, 1.0, false); 4]);
        items.extend(vec![item(2019, 6, 1, 1.0, false); 4]);
        let sections = Grouping::Month.sections(&items);
        let aspects = vec![1.0; items.len()];
        let layout = Layout::new(&sections, &aspects, params(412.0, 100.0, TileStyle::Square));
        let marks = layout.year_marks(&sections);
        let years: Vec<_> = marks.iter().map(|mark| mark.year).collect();
        assert_eq!(years, [2026, 2025, 2019]);
        assert_eq!(marks[0].offset, 0.0);
        // At a year's offset, the top of the content shows that year.
        for mark in &marks {
            let section = layout.section_at(mark.offset + 50.0).expect("section");
            assert!(matches!(
                sections[section as usize].key,
                SectionKey::Month { year, .. } if year == mark.year
            ));
        }

        let max_offset = layout.height() - 300.0;
        assert_eq!(offset_for_fraction(0.5, max_offset), max_offset / 2.0);
        assert_eq!(offset_for_fraction(1.4, max_offset), max_offset);
        assert_eq!(fraction_for_offset(max_offset / 4.0, max_offset), 0.25);
        assert_eq!(fraction_for_offset(10.0, 0.0), 0.0);
    }

    #[test]
    fn crowded_year_labels_are_thinned_top_down() {
        assert_eq!(
            spaced_labels(&[0.0, 5.0, 20.0, 31.0, 40.0, 100.0], 18.0),
            [0, 2, 4, 5]
        );
        assert!(spaced_labels(&[], 18.0).is_empty());
    }

    #[test]
    fn whole_pictures_are_centred_in_their_cell() {
        let cell = Rect {
            x: 10.0,
            y: 20.0,
            width: 100.0,
            height: 100.0,
        };
        let landscape = cell.contain(2.0);
        assert_eq!(
            (landscape.x, landscape.y, landscape.width, landscape.height),
            (10.0, 45.0, 100.0, 50.0)
        );
        let portrait = cell.contain(0.5);
        assert_eq!(
            (portrait.x, portrait.y, portrait.width, portrait.height),
            (35.0, 20.0, 50.0, 100.0)
        );
    }
}
