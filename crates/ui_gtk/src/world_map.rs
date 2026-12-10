// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! A small map with a dot at one position: where a picture was taken,
//! among its facts. It shows the whole world or, when the user chose a
//! closer view in Settings ([`PlaceMap`]), the land around the place.
//!
//! The land is one of `glister-places`' built-in outlines, filled in the
//! widget's colour over a fainter ground. The dot is a child the
//! stylesheet draws, in the accent colour. Nothing is read from disk or
//! the network.
//!
//! The whole world is laid flat in the Equal Earth projection, on a
//! ground of its shape. Its drawing is in "map units", which any size of
//! map scales: `x` from 0 (180° W) to 1 (180° E) and `y` from 0 (the North
//! Pole) down to `1.0 / ASPECT` (the South Pole). [`land`] and [`ground`]
//! are paths in these units and [`map_point`] places a position in them.
//!
//! A closer view has the place in its middle, in a rectangle with rounded
//! corners, as wide over its height as the world's map. Its land is the
//! detailed outline, of which the map keeps what the view can show
//! ([`land_around`]), as a path in degrees from the place: a degree of
//! latitude is as long everywhere, and a degree of longitude as long as
//! it is at the place ([`reach`]). So distances are true at the place and
//! along its meridian; at the top and bottom of the widest view, widths
//! are 15 % off at the latitude of Paris and 20 % at Oslo's. Past 180°
//! the land goes on, a turn of the world away; past a pole there is only
//! ground, and nearer a pole than 80° the land is drawn as wide as at
//! 80°.

use std::cell::{Cell, RefCell};
use std::time::Instant;

use glister_places::outline::{
    EQUAL_EARTH_HALF_HEIGHT, EQUAL_EARTH_HALF_WIDTH, Outline, equal_earth,
};
use gtk::{glib, graphene, gsk, prelude::*, subclass::prelude::*};

use crate::source::{PlaceMap, Position};

/// The world's width over its height, and any map's.
pub const ASPECT: f64 = EQUAL_EARTH_HALF_WIDTH / EQUAL_EARTH_HALF_HEIGHT;

/// How faint the ground is, against the land.
const GROUND: f32 = 0.22;

/// The radius of the corners of a closer view: the exposure cells'
/// `border-radius` in style.css.
const CORNER: f32 = 7.0;

/// The length of a degree of latitude, in kilometres.
const DEGREE_KM: f64 = 111.195;

/// A closer view nearer a pole than this latitude is drawn as at it:
/// towards the pole a degree of longitude shrinks to nothing, and the map
/// would stretch without end.
const LAST_LATITUDE: f64 = 80.0;

/// How many degrees of longitude and of latitude a closer view `width_km`
/// across shows on each side of a place at `latitude`.
pub fn reach(latitude: f64, width_km: u32) -> (f64, f64) {
    let half = f64::from(width_km) / 2.0 / DEGREE_KM;
    let nearer_the_equator = latitude.clamp(-LAST_LATITUDE, LAST_LATITUDE);
    (half / nearer_the_equator.to_radians().cos(), half / ASPECT)
}

/// The land of a closer view `width_km` across around `position`, to fill
/// with the even-odd rule: `x` is the longitude and `y` the latitude, in
/// degrees from the place, so north is down until the map turns it over.
///
/// What the view cannot show is left out, which keeps filling it cheap:
/// of the points that follow one another beyond the same edge of the
/// view, only the first and the last are kept. The straight line between
/// them stays beyond that edge, so the land in view is the same.
pub fn land_around(position: Position, width_km: u32) -> gsk::Path {
    let started = Instant::now();
    let (east, north) = reach(position.latitude, width_km);
    // The edges of the view a point is beyond, one bit each.
    let beyond = |x: f64, y: f64| {
        u8::from(x < -east)
            | u8::from(x > east) << 1
            | u8::from(y < -north) << 2
            | u8::from(y > north) << 3
    };
    let land = gsk::PathBuilder::new();
    let mut kept: Vec<(f64, f64)> = Vec::new();
    let mut points = 0;
    // The world as it is, and a turn to the west or the east for a view
    // that looks past 180°.
    for turn in [-360.0, 0.0, 360.0] {
        let nearer = turn - position.longitude;
        if nearer - 180.0 > east || nearer + 180.0 < -east {
            continue;
        }
        for ring in Outline::detailed().rings() {
            kept.clear();
            // The edges that the last point kept, and every point left
            // out since, are all beyond; and the last point left out.
            let (mut shared, mut left_out) = (0, None);
            for point in ring {
                let (x, y) = (point.longitude + nearer, point.latitude - position.latitude);
                let edges = beyond(x, y);
                if shared & edges != 0 {
                    shared &= edges;
                    left_out = Some((x, y));
                    continue;
                }
                kept.extend(left_out.take());
                kept.push((x, y));
                shared = edges;
            }
            kept.extend(left_out);
            // Two points enclose nothing: a ring wholly beyond one edge.
            if kept.len() < 3 {
                continue;
            }
            for (index, (x, y)) in kept.iter().enumerate() {
                if index == 0 {
                    land.move_to(*x as f32, *y as f32);
                } else {
                    land.line_to(*x as f32, *y as f32);
                }
            }
            land.close();
            points += kept.len();
        }
    }
    let land = land.to_path();
    glister_profiler::profile!(
        "world map: {points} points around the place laid out in {:.2}ms",
        started.elapsed().as_secs_f64() * 1000.0
    );
    land
}

/// Where a position is on the map, in map units.
pub fn map_point(latitude: f64, longitude: f64) -> (f32, f32) {
    let (x, y) = equal_earth(latitude, longitude);
    let width = 2.0 * EQUAL_EARTH_HALF_WIDTH;
    (
        ((x + EQUAL_EARTH_HALF_WIDTH) / width) as f32,
        ((EQUAL_EARTH_HALF_HEIGHT - y) / width) as f32,
    )
}

thread_local! {
    /// The paths of [`land`] and [`ground`], made by the first map drawn.
    static PATHS: (gsk::Path, gsk::Path) = paths();
}

fn paths() -> (gsk::Path, gsk::Path) {
    let started = Instant::now();
    let land = gsk::PathBuilder::new();
    for ring in Outline::world().rings() {
        for (index, point) in ring.iter().enumerate() {
            let (x, y) = map_point(point.latitude, point.longitude);
            if index == 0 {
                land.move_to(x, y);
            } else {
                land.line_to(x, y);
            }
        }
        land.close();
    }
    // Up the eastern edge and down the western one: the poles, which the
    // projection draws as lines, close the shape.
    let ground = gsk::PathBuilder::new();
    let edge = (-90_i16..=90).step_by(3).map(f64::from);
    for (index, (latitude, longitude)) in edge
        .clone()
        .map(|latitude| (latitude, 180.0))
        .chain(edge.rev().map(|latitude| (latitude, -180.0)))
        .enumerate()
    {
        let (x, y) = map_point(latitude, longitude);
        if index == 0 {
            ground.move_to(x, y);
        } else {
            ground.line_to(x, y);
        }
    }
    ground.close();
    let paths = (land.to_path(), ground.to_path());
    glister_profiler::profile!(
        "world map: outline laid out in {:.2}ms",
        started.elapsed().as_secs_f64() * 1000.0
    );
    paths
}

/// The world's land in map units, to fill with the even-odd rule.
pub fn land() -> gsk::Path {
    PATHS.with(|(land, _)| land.clone())
}

/// The shape of the whole world in map units: what the land lies on.
pub fn ground() -> gsk::Path {
    PATHS.with(|(_, ground)| ground.clone())
}

mod imp {
    use super::*;

    pub struct WorldMap {
        /// The place shown: the stylesheet draws it (`worldmap > .place`).
        pub(super) dot: gtk::Box,
        pub(super) position: Cell<Option<Position>>,
        /// How much of the world shows.
        pub(super) shown: Cell<PlaceMap>,
        /// The land of the closer view, once drawn: [`land_around`] the
        /// position.
        pub(super) around: RefCell<Option<gsk::Path>>,
    }

    impl Default for WorldMap {
        fn default() -> Self {
            let dot = gtk::Box::new(gtk::Orientation::Horizontal, 0);
            dot.add_css_class("place");
            dot.set_visible(false);
            Self {
                dot,
                position: Cell::new(None),
                shown: Cell::new(PlaceMap::default()),
                around: RefCell::new(None),
            }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for WorldMap {
        const NAME: &'static str = "GlisterWorldMap";
        type Type = super::WorldMap;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_css_name("worldmap");
            // What the map shows is said in words beside it.
            klass.set_accessible_role(gtk::AccessibleRole::Presentation);
        }
    }

    impl ObjectImpl for WorldMap {
        fn constructed(&self) {
            self.parent_constructed();
            let map = self.obj();
            map.set_hexpand(true);
            map.set_can_target(false);
            self.dot.set_parent(&*map);
        }

        fn dispose(&self) {
            self.dot.unparent();
        }
    }

    impl WidgetImpl for WorldMap {
        fn request_mode(&self) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::HeightForWidth
        }

        /// As wide as it is given, and as high as the world is then.
        fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            let height = match orientation {
                gtk::Orientation::Vertical if for_size > 0 => {
                    (f64::from(for_size) / ASPECT).ceil() as i32
                }
                _ => 0,
            };
            (height, height, -1, -1)
        }

        fn size_allocate(&self, width: i32, height: i32, _baseline: i32) {
            let Some(position) = self.position.get().filter(|_| self.dot.is_visible()) else {
                return;
            };
            let (dot_width, _, _, _) = self.dot.measure(gtk::Orientation::Horizontal, -1);
            let (dot_height, _, _, _) = self.dot.measure(gtk::Orientation::Vertical, dot_width);
            let (x, y) = match self.shown.get() {
                PlaceMap::World => {
                    let (x, y) = map_point(position.latitude, position.longitude);
                    (x * width as f32, y * width as f32)
                }
                // A closer view has the place in its middle.
                _ => (width as f32 / 2.0, height as f32 / 2.0),
            };
            // Centred on the place, to a fraction of a pixel.
            let corner =
                graphene::Point::new(x - dot_width as f32 / 2.0, y - dot_height as f32 / 2.0);
            self.dot.allocate(
                dot_width,
                dot_height,
                -1,
                Some(gsk::Transform::new().translate(&corner)),
            );
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let map = self.obj();
            let (width, height) = (map.width() as f32, map.height() as f32);
            if width <= 0.0 {
                return;
            }
            let land_colour = map.color();
            let mut ground_colour = land_colour;
            ground_colour.set_alpha(land_colour.alpha() * GROUND);
            match (self.position.get(), self.shown.get().width_km()) {
                (Some(position), Some(width_km)) => {
                    let bounds = graphene::Rect::new(0.0, 0.0, width, height);
                    snapshot.push_rounded_clip(&gsk::RoundedRect::from_rect(bounds, CORNER));
                    snapshot.append_color(&ground_colour, &bounds);
                    let (east, north) = reach(position.latitude, width_km);
                    let land = self
                        .around
                        .borrow_mut()
                        .get_or_insert_with(|| land_around(position, width_km))
                        .clone();
                    snapshot.save();
                    snapshot.translate(&graphene::Point::new(width / 2.0, height / 2.0));
                    // The view's width over the degrees across it, each
                    // way; north is up.
                    snapshot.scale(
                        width / (2.0 * east) as f32,
                        -width / (2.0 * north * ASPECT) as f32,
                    );
                    snapshot.append_fill(&land, gsk::FillRule::EvenOdd, &land_colour);
                    snapshot.restore();
                    snapshot.pop();
                }
                _ => {
                    snapshot.save();
                    snapshot.scale(width, width);
                    snapshot.append_fill(&ground(), gsk::FillRule::Winding, &ground_colour);
                    snapshot.append_fill(&land(), gsk::FillRule::EvenOdd, &land_colour);
                    snapshot.restore();
                }
            }
            map.snapshot_child(&self.dot, snapshot);
        }
    }
}

glib::wrapper! {
    pub struct WorldMap(ObjectSubclass<imp::WorldMap>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Default for WorldMap {
    fn default() -> Self {
        glib::Object::new()
    }
}

impl WorldMap {
    /// Shows the dot at `position`, or none.
    pub fn set_position(&self, position: Option<Position>) {
        if self.imp().position.replace(position) != position {
            // A closer view draws other land around another place.
            self.imp().around.take();
            self.queue_draw();
        }
        self.imp().dot.set_visible(position.is_some());
        self.queue_allocate();
    }

    /// Shows the whole world, or a closer view around the position.
    pub fn set_shown(&self, shown: PlaceMap) {
        if self.imp().shown.replace(shown) != shown {
            self.imp().around.take();
            self.queue_allocate();
            self.queue_draw();
        }
    }

    /// Where the dot's centre is in the map, when it shows.
    #[cfg(test)]
    pub fn dot_centre(&self) -> Option<(f32, f32)> {
        let dot = &self.imp().dot;
        let bounds = dot.compute_bounds(self).filter(|_| dot.is_visible())?;
        Some((bounds.center().x(), bounds.center().y()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positions_land_where_the_map_shows_them() {
        let close = |a: f32, b: f32| (a - b).abs() < 1e-5;
        // The centre, the ends of the equator, and the poles.
        let (x, y) = map_point(0.0, 0.0);
        assert!(close(x, 0.5) && close(y, 0.5 / ASPECT as f32));
        assert!(close(map_point(0.0, -180.0).0, 0.0));
        assert!(close(map_point(0.0, 180.0).0, 1.0));
        assert!(close(map_point(90.0, 0.0).1, 0.0));
        assert!(close(map_point(-90.0, 0.0).1, 1.0 / ASPECT as f32));
        // North is up and east is right.
        let (x, y) = map_point(48.85, 2.35);
        assert!(x > 0.5 && y < 0.5 / ASPECT as f32);
    }

    #[test]
    fn a_closer_view_reaches_as_far_as_asked() {
        let close = |a: f64, b: f64| (a - b).abs() < 0.01;
        // On the equator, a degree is as long both ways: 1,000 km is 9°.
        let (east, north) = reach(0.0, 2000);
        assert!(close(east, 8.99), "{east}");
        assert!(close(north, east / ASPECT));
        // At 60°, a degree of longitude is half as long, north or south.
        assert!(close(reach(60.0, 2000).0, 2.0 * east));
        assert!(close(reach(-60.0, 2000).0, 2.0 * east));
        assert!(close(reach(60.0, 2000).1, north));
        // Half the width, half the degrees.
        assert!(close(reach(0.0, 1000).0, east / 2.0));
        // At a pole, as at 80°: less than a quarter of a turn each way.
        let (east, _) = reach(90.0, 3000);
        assert!(close(east, reach(80.0, 3000).0) && east < 90.0, "{east}");
    }

    /// Whether the closer view around a place shows land at a position.
    fn land_at(around: (f64, f64), width_km: u32, latitude: f64, longitude: f64) -> bool {
        let position = Position {
            latitude: around.0,
            longitude: around.1,
        };
        land_around(position, width_km).in_fill(
            &graphene::Point::new((longitude - around.1) as f32, (latitude - around.0) as f32),
            gsk::FillRule::EvenOdd,
        )
    }

    #[gtk::test]
    fn a_closer_view_shows_the_land_around_the_place() {
        // Around Paris: Paris, London and Majorca are land; the Channel
        // and the Bay of Biscay are not.
        let paris = (48.85, 2.35);
        for width in [1000, 2000, 3000] {
            assert!(land_at(paris, width, 48.85, 2.35));
            assert!(land_at(paris, width, 51.5, -0.1));
            assert!(!land_at(paris, width, 50.2, -1.0));
            assert!(!land_at(paris, width, 45.5, -4.0));
        }
        // Majorca is south of the widest view, which is half as high as
        // wide: left out, as all the view cannot show. So the views have
        // far fewer points than the outline's 59,247, and the closest one
        // the fewest.
        assert!(!land_at(paris, 3000, 39.6, 2.9));
        let points = |width| {
            let position = Position {
                latitude: paris.0,
                longitude: paris.1,
            };
            let mut count = 0;
            land_around(position, width).foreach(gsk::PathForeachFlags::empty(), |_, _, _, _| {
                count += 1;
                glib::ControlFlow::Continue
            });
            count
        };
        let (widest, closest) = (points(3000), points(1000));
        assert!(closest < widest && widest < 15_000, "{closest} {widest}");
        assert!(closest > 100, "{closest}");
    }

    #[gtk::test]
    fn a_closer_view_goes_on_past_180_degrees_and_past_a_pole() {
        // From Fiji, west of 180°: Savai'i in Samoa, east of it, 9.6° of
        // longitude further east, and Viti Levu, on this side.
        let fiji = (-17.8, 178.0);
        assert!(land_at(fiji, 3000, -13.6, -172.4 + 360.0));
        assert!(land_at(fiji, 3000, -17.8, 178.0));
        // And from Samoa, east of 180°, Viti Levu to the west.
        assert!(land_at((-13.6, -172.4), 3000, -17.8, 178.0 - 360.0));
        // The open sea between them.
        assert!(!land_at(fiji, 3000, -15.0, 183.0));
        // At the South Pole, land all around; at the North Pole, none
        // within 500 km.
        assert!(land_at((-90.0, 0.0), 1000, -89.0, 0.0));
        assert!(land_at((-90.0, 0.0), 3000, -88.0, 60.0));
        assert!(!land_at((90.0, 0.0), 1000, 89.0, 0.0));
    }
}
