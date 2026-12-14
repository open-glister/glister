// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The map's outlines, drawn ahead into square pictures, "tiles", on
//! threads of their own ([`Tiles`]): a frame then only places the tiles
//! in view, so panning costs the same at every zoom, and the frosted
//! panes blur pictures, not outlines.
//!
//! A tile is [`TILE`] pixels square at the zoom it was drawn for, in the
//! screen's own pixels. The view asks for the tiles it shows, and those
//! one tile around it, which it is about to show. While a tile is not
//! drawn yet, the tiles of the zoom shown before stand in for it, larger
//! or smaller; a thread skips the tiles of a zoom no longer shown.

use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Instant,
};

use glister_places::map::{GRID, HEIGHT, Layer, Outlines, Point, world_pixels};
use gtk::{cairo, gdk, glib, graphene, prelude::*};

use super::Palette;

/// The side of a tile, in pixels.
pub(super) const TILE: f64 = 256.0;

/// How many threads draw tiles.
const THREADS: usize = 3;

/// A tile: of a zoom, at a column and a row of the world drawn at that
/// zoom, at a screen's scale, in a theme.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct Key {
    /// The zoom's bits: the zoom itself, compared exactly.
    zoom: u64,
    column: i32,
    row: i32,
    /// The scale's bits: how many of the screen's pixels a pixel is.
    scale: u64,
    dark: bool,
}

impl Key {
    fn zoom(self) -> f64 {
        f64::from_bits(self.zoom)
    }

    fn scale(self) -> f64 {
        f64::from_bits(self.scale)
    }

    /// The same tile drawn for another zoom, scale or theme.
    fn same_drawing(self, other: Self) -> bool {
        (self.zoom, self.scale, self.dark) == (other.zoom, other.scale, other.dark)
    }
}

/// What a thread is asked to draw.
struct Job {
    key: Key,
    palette: &'static Palette,
}

/// A tile drawn: its pixels, premultiplied, in cairo's order, `side`
/// square, `stride` bytes a row.
pub(super) struct Drawn {
    key: Key,
    pixels: glib::Bytes,
    side: i32,
    stride: usize,
}

/// The tiles of a map: those drawn, and those asked for.
pub(super) struct Tiles {
    jobs: async_channel::Sender<Job>,
    /// The zoom whose tiles the view shows, as bits: the threads skip
    /// the tiles of any other.
    wanted: Arc<AtomicU64>,
    /// Each tile drawn, or asked for and not drawn yet.
    tiles: HashMap<Key, Option<gdk::Texture>>,
    /// When the tiles of the view were asked for, until they are all
    /// drawn.
    asked: Option<Instant>,
}

impl Tiles {
    /// Tiles of `outlines`, drawn on threads that end with them. The
    /// tiles drawn arrive on the receiver, for [`Self::add`].
    pub(super) fn new(outlines: Arc<Outlines>) -> (Self, async_channel::Receiver<Drawn>) {
        let (jobs, asked) = async_channel::unbounded::<Job>();
        let (done, drawn) = async_channel::unbounded();
        let wanted = Arc::new(AtomicU64::new(f64::NAN.to_bits()));
        for index in 0..THREADS {
            let (asked, done) = (asked.clone(), done.clone());
            let (outlines, wanted) = (Arc::clone(&outlines), Arc::clone(&wanted));
            let spawned = std::thread::Builder::new()
                .name(format!("glister-map-{index}"))
                .spawn(move || {
                    while let Ok(job) = asked.recv_blocking() {
                        if job.key.zoom != wanted.load(Ordering::Relaxed) {
                            continue;
                        }
                        if let Some(drawn) = draw(&outlines, job.key, job.palette)
                            && done.send_blocking(drawn).is_err()
                        {
                            break;
                        }
                    }
                });
            if let Err(error) = spawned {
                eprintln!("glister: cannot draw the map: {error}");
            }
        }
        let tiles = Self {
            jobs,
            wanted,
            tiles: HashMap::new(),
            asked: None,
        };
        (tiles, drawn)
    }

    /// Keeps a tile drawn, when it is still wanted: whether it is.
    pub(super) fn add(&mut self, drawn: Drawn) -> bool {
        let Some(tile @ None) = self.tiles.get_mut(&drawn.key) else {
            return false;
        };
        *tile = Some(
            gdk::MemoryTexture::new(
                drawn.side,
                drawn.side,
                gdk::MemoryFormat::B8g8r8a8Premultiplied,
                &drawn.pixels,
                drawn.stride,
            )
            .upcast(),
        );
        true
    }

    /// Draws the tiles of a view: the map drawn `world` pixels wide with
    /// its north-west corner at `origin`, over a widget `size` large, on
    /// a screen of `scale`, in `palette`'s colours. Asks for those not
    /// drawn yet and the ones around, and lets go of those far away.
    pub(super) fn snapshot(
        &mut self,
        snapshot: &gtk::Snapshot,
        (zoom, origin): (f64, (f64, f64)),
        size: (f64, f64),
        scale: f64,
        palette: &'static Palette,
    ) {
        // On whole pixels of the screen: tiles drawn at this zoom are
        // copied pixel for pixel.
        let origin = (
            (origin.0 * scale).round() / scale,
            (origin.1 * scale).round() / scale,
        );
        let key = |column: i32, row: i32| Key {
            zoom: zoom.to_bits(),
            column,
            row,
            scale: scale.to_bits(),
            dark: std::ptr::eq(palette, &super::DARK),
        };
        let current = key(0, 0);
        if self.wanted.swap(current.zoom, Ordering::Relaxed) != current.zoom {
            // What was asked for another zoom will not be drawn.
            self.tiles
                .retain(|key, tile| tile.is_some() || key.same_drawing(current));
            self.asked = None;
        }

        // The columns and rows in view, from the first to the last.
        let tiles_across = zoom.exp2();
        let span = |from: f64, length: f64, count: f64| {
            let first = (-from / TILE).floor().max(0.0);
            let last = ((length - from) / TILE).floor().min(count.ceil() - 1.0);
            (first as i32, last as i32)
        };
        let columns = span(origin.0, size.0, tiles_across);
        let rows = span(origin.1, size.1, tiles_across * HEIGHT);
        let in_view = |key: &Key, around: i32| {
            (columns.0 - around..=columns.1 + around).contains(&key.column)
                && (rows.0 - around..=rows.1 + around).contains(&key.row)
        };

        // Those in view first, then the ones around.
        let mut missing = 0;
        for around in [0, 1] {
            for row in rows.0 - around..=rows.1 + around {
                for column in columns.0 - around..=columns.1 + around {
                    let key = key(column, row);
                    let beyond = column < 0
                        || row < 0
                        || f64::from(column) >= tiles_across
                        || f64::from(row) >= tiles_across * HEIGHT;
                    if beyond || (around > 0 && in_view(&key, 0)) {
                        continue;
                    }
                    let tile = self.tiles.entry(key).or_insert_with(|| {
                        let _ = self.jobs.send_blocking(Job { key, palette });
                        None
                    });
                    if around == 0 && tile.is_none() {
                        missing += 1;
                    }
                }
            }
        }
        match (missing, self.asked) {
            (0, Some(asked)) => {
                glister_profiler::profile!(
                    "place map: the tiles in view drawn {:.1}ms after they were asked for",
                    asked.elapsed().as_secs_f64() * 1000.0
                );
                self.asked = None;
            }
            (1.., None) => self.asked = Some(Instant::now()),
            _ => {}
        }

        // The other zooms' tiles stand in for those missing, under them;
        // once none is missing, they go, with the tiles far from the view.
        self.tiles.retain(|key, tile| {
            if key.same_drawing(current) {
                in_view(key, 2)
            } else {
                missing > 0 && tile.is_some()
            }
        });
        let mut shown: Vec<(&Key, &gdk::Texture)> = self
            .tiles
            .iter()
            .filter_map(|(key, tile)| Some((key, tile.as_ref()?)))
            .collect();
        shown.sort_by_key(|(key, _)| key.same_drawing(current));
        for (key, texture) in shown {
            let side = TILE * (zoom - key.zoom()).exp2();
            let bounds = graphene::Rect::new(
                (origin.0 + f64::from(key.column) * side) as f32,
                (origin.1 + f64::from(key.row) * side) as f32,
                side as f32,
                side as f32,
            );
            if bounds.x() < size.0 as f32
                && bounds.y() < size.1 as f32
                && bounds.x() + bounds.width() > 0.0
                && bounds.y() + bounds.height() > 0.0
            {
                snapshot.append_texture(texture, &bounds);
            }
        }
    }
}

impl Drop for Tiles {
    /// The threads skip what is still asked for, then end.
    fn drop(&mut self) {
        self.wanted.store(f64::NAN.to_bits(), Ordering::Relaxed);
    }
}

/// How far past a tile's edges the outlines it draws are read, in its
/// pixels: a stroke beside the edge reaches into it.
const MARGIN: f64 = 3.0;

/// What a shape traced is drawn as.
#[derive(Clone, Copy, PartialEq)]
enum Trace {
    /// An area, filled: it is traced whole, closed.
    Area,
    /// A line, stroked: its steps outside the tile are left out.
    Line,
    /// A dashed line: it is traced whole, as its dashes count from its
    /// start, the same in each tile it crosses.
    Dashed,
}

/// Draws a tile of `outlines`: the land, the built-up areas and the lakes
/// on the water, then the shores, the rivers, the regions' borders and
/// the countries'. Nothing when cairo cannot.
fn draw(outlines: &Outlines, key: Key, palette: &Palette) -> Option<Drawn> {
    let started = Instant::now();
    let (zoom, scale) = (key.zoom(), key.scale());
    let side = (TILE * scale).round() as i32;
    let mut surface = cairo::ImageSurface::create(cairo::Format::ARgb32, side, side).ok()?;
    {
        let cairo = cairo::Context::new(&surface).ok()?;
        // A step of the file's grid in the tile's pixels, and where the
        // tile's corner is on the grid.
        let step = world_pixels(zoom) * scale / GRID;
        let corner = (
            f64::from(key.column) * f64::from(side),
            f64::from(key.row) * f64::from(side),
        );
        let level = outlines.level_at(zoom);
        let (columns, rows) = outlines.tiles_of(level);
        let file_tile = GRID / f64::from(columns);
        let reach = |from: f64, count: u32| {
            let at = |pixels: f64| {
                (pixels / step / file_tile)
                    .floor()
                    .clamp(0.0, f64::from(count) - 1.0) as u32
            };
            at(from - MARGIN * scale)..=at(from + f64::from(side) + MARGIN * scale)
        };
        let read: Vec<_> = reach(corner.1, rows)
            .flat_map(|row| reach(corner.0, columns).map(move |column| (column, row)))
            .map(|(column, row)| outlines.tile(level, column, row))
            .collect();

        // Which side of the tile a point is beyond, if any, a bit for
        // each: a line's step from one point to one beyond the same side
        // draws nothing in the tile.
        let (low, high) = (-MARGIN * scale, f64::from(side) + MARGIN * scale);
        let beyond = |(x, y): (f64, f64)| {
            u8::from(x < low)
                | u8::from(x > high) << 1
                | u8::from(y < low) << 2
                | u8::from(y > high) << 3
        };
        // A point within half a pixel of the last one drawn adds nothing
        // but work, most of all at wide views.
        let trace = |shape: &[Point], trace: Trace| {
            let mut last: Option<(f64, f64)> = None;
            let mut drawing = false;
            for (index, point) in shape.iter().enumerate() {
                let at = (
                    f64::from(point[0]) * step - corner.0,
                    f64::from(point[1]) * step - corner.1,
                );
                let Some(from) = last else {
                    last = Some(at);
                    continue;
                };
                if (at.0 - from.0).abs() + (at.1 - from.1).abs() < 0.5 && index + 1 < shape.len() {
                    continue;
                }
                last = Some(at);
                if trace == Trace::Line && beyond(from) & beyond(at) != 0 {
                    drawing = false;
                    continue;
                }
                if !drawing {
                    cairo.move_to(from.0, from.1);
                    drawing = true;
                }
                cairo.line_to(at.0, at.1);
            }
            if trace == Trace::Area && drawing {
                cairo.close_path();
            }
        };
        let set_colour = |colour: &gdk::RGBA| {
            cairo.set_source_rgba(
                colour.red().into(),
                colour.green().into(),
                colour.blue().into(),
                colour.alpha().into(),
            );
        };
        set_colour(&palette.water);
        cairo.paint().ok()?;
        // The areas, each layer in one path: two tiles' halves of an
        // area meet without a seam.
        cairo.set_fill_rule(cairo::FillRule::EvenOdd);
        for (layer, colour) in [
            (Layer::Land, &palette.land),
            (Layer::BuiltUp, &palette.built_up),
            (Layer::Lake, &palette.water),
        ] {
            for tile in &read {
                for ring in tile.shapes(layer) {
                    trace(ring, Trace::Area);
                }
            }
            set_colour(colour);
            cairo.fill().ok()?;
        }
        cairo.set_line_join(cairo::LineJoin::Round);
        cairo.set_line_cap(cairo::LineCap::Round);
        let stroke = |width: f64, colour: &gdk::RGBA| {
            cairo.set_line_width(width * scale);
            set_colour(colour);
            cairo.stroke().ok()
        };
        for tile in &read {
            for layer in [Layer::Land, Layer::Lake] {
                for line in tile.outlines(layer) {
                    trace(&line, Trace::Line);
                }
            }
        }
        stroke(1.0, &palette.coast)?;
        for (layer, width, colour) in [
            (Layer::River, 1.1, &palette.river),
            (Layer::Division, 0.9, &palette.division),
        ] {
            for tile in &read {
                for line in tile.shapes(layer) {
                    trace(line, Trace::Line);
                }
            }
            stroke(width, colour)?;
        }
        for tile in &read {
            for line in tile.shapes(Layer::Border) {
                trace(line, Trace::Dashed);
            }
        }
        cairo.set_line_cap(cairo::LineCap::Butt);
        cairo.set_dash(&[7.0 * scale, 3.0 * scale, 1.5 * scale, 3.0 * scale], 0.0);
        stroke(1.2, &palette.border)?;
    }
    surface.flush();
    let stride = surface.stride() as usize;
    let pixels = glib::Bytes::from_owned(surface.data().ok()?.to_vec());
    glister_profiler::profile!(
        "place map: a tile drawn in {:.2}ms",
        started.elapsed().as_secs_f64() * 1000.0
    );
    Some(Drawn {
        key,
        pixels,
        side,
        stride,
    })
}
