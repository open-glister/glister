// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! A small map of the world with a dot at one position: where a picture
//! was taken, among its facts.
//!
//! The land is `glister-places`' built-in outline, laid flat in the Equal
//! Earth projection and filled in the widget's colour over a fainter
//! ground the shape of the whole world. The dot is a child the stylesheet
//! draws, in the accent colour. Nothing is read from disk or the network.
//!
//! The map's drawing is in "map units", which any size of map scales:
//! `x` from 0 (180° W) to 1 (180° E) and `y` from 0 (the North Pole)
//! down to `1.0 / ASPECT` (the South Pole). [`land`] and [`ground`] are
//! paths in these units and [`map_point`] places a position in them.

use std::cell::Cell;
use std::time::Instant;

use glister_places::outline::{
    EQUAL_EARTH_HALF_HEIGHT, EQUAL_EARTH_HALF_WIDTH, Outline, equal_earth,
};
use gtk::{glib, graphene, gsk, prelude::*, subclass::prelude::*};

use crate::source::Position;

/// The world's width over its height.
pub const ASPECT: f64 = EQUAL_EARTH_HALF_WIDTH / EQUAL_EARTH_HALF_HEIGHT;

/// How faint the ground is, against the land.
const GROUND: f32 = 0.22;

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
    }

    impl Default for WorldMap {
        fn default() -> Self {
            let dot = gtk::Box::new(gtk::Orientation::Horizontal, 0);
            dot.add_css_class("place");
            dot.set_visible(false);
            Self {
                dot,
                position: Cell::new(None),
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

        fn size_allocate(&self, width: i32, _height: i32, _baseline: i32) {
            let Some(position) = self.position.get().filter(|_| self.dot.is_visible()) else {
                return;
            };
            let (dot_width, _, _, _) = self.dot.measure(gtk::Orientation::Horizontal, -1);
            let (dot_height, _, _, _) = self.dot.measure(gtk::Orientation::Vertical, dot_width);
            let (x, y) = map_point(position.latitude, position.longitude);
            // Centred on the place, to a fraction of a pixel.
            let corner = graphene::Point::new(
                x * width as f32 - dot_width as f32 / 2.0,
                y * width as f32 - dot_height as f32 / 2.0,
            );
            self.dot.allocate(
                dot_width,
                dot_height,
                -1,
                Some(gsk::Transform::new().translate(&corner)),
            );
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let map = self.obj();
            let width = map.width() as f32;
            if width <= 0.0 {
                return;
            }
            let land_colour = map.color();
            let mut ground_colour = land_colour;
            ground_colour.set_alpha(land_colour.alpha() * GROUND);
            snapshot.save();
            snapshot.scale(width, width);
            snapshot.append_fill(&ground(), gsk::FillRule::Winding, &ground_colour);
            snapshot.append_fill(&land(), gsk::FillRule::EvenOdd, &land_colour);
            snapshot.restore();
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
        self.imp().position.set(position);
        self.imp().dot.set_visible(position.is_some());
        self.queue_allocate();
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
}
