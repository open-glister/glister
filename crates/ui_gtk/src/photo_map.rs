// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The map of photos (#41): where the timeline's pictures were taken, on
//! Glister's own offline map ([`crate::map_view`]), which fills the page
//! under the frosted header. Pictures close together share one round
//! marker in the accent colour that counts them; a single one is a smaller
//! dot ([`Markers`]). Markers are grouped once for every half zoom, as
//! places of the map ([`groups`]): panning never moves one.
//!
//! A click on a marker zooms in on its pictures when a closer zoom
//! separates them. When none would, as close as the map goes, the window
//! shows them in the grid, as "Show pictures nearby" does ([`Spot`]),
//! named after the town of the place index nearest to them. A click
//! elsewhere does nothing; dragging pans; with the focus, the arrows pan
//! and `+` and `-` zoom. Markers take no keyboard focus.
//!
//! The window reads the located items in one query whenever the page shows
//! or the timeline changes, keeps those the timeline shows (hidden items
//! never show), and groups them on another thread ([`grouped`]); the
//! markers shown meanwhile stay. The view stays as the user left it while
//! the window lives: only the first items to arrive bring the map to them
//! all. Without any, it shows the world, and says that no picture has a
//! place yet; the next to arrive are brought into view again.

mod groups;

use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    rc::Rc,
    sync::Arc,
    time::Instant,
};

use glister_places::map::{self, Names, level_at};
use gtk::{gdk, glib, graphene, gsk, pango, prelude::*, subclass::prelude::*};

use groups::Group;
pub use groups::Groups;

use crate::{
    glass::{GlassFrame, Pane},
    map_view::{self, CLOSEST_METRES_PER_PIXEL, MapView, Picture},
    source::{Atlas, ItemId, Located, Position},
};

/// The radius of a group's marker, and of a single picture's dot, in
/// pixels.
const GROUP_RADIUS: f64 = 15.0;
const DOT_RADIUS: f64 = 6.0;

/// How far around a dot a click still takes it, in pixels.
const DOT_REACH: f64 = 9.0;

/// How many markers' pictures are kept, at most.
const PICTURES_KEPT: usize = 512;

/// The radii of the frosted panes' corners, as the stylesheet rounds them:
/// the line saying there is nothing, and the zoom buttons.
const LINE_RADIUS: f32 = 11.0;
const ZOOM_RADIUS: f32 = 9.0;

/// What a marker says: its count, shortened past a thousand ("1.2k",
/// "12k"), rounded down so it never says more than there is.
pub fn count_label(count: usize) -> String {
    match count {
        0..1_000 => count.to_string(),
        1_000..10_000 if count % 1_000 < 100 => format!("{}k", count / 1_000),
        1_000..10_000 => format!("{}.{}k", count / 1_000, count % 1_000 / 100),
        _ => format!("{}k", count / 1_000),
    }
}

/// The located items the timeline shows, `shown`, grouped: for any
/// thread, as it takes a few tens of milliseconds for a large library.
pub fn grouped(located: Vec<Located>, shown: Vec<ItemId>) -> Groups {
    let started = Instant::now();
    let shown: HashSet<ItemId> = shown.into_iter().collect();
    let items: Vec<(ItemId, (f64, f64))> = located
        .into_iter()
        .filter(|item| shown.contains(&item.id))
        .map(|item| {
            let Position {
                latitude,
                longitude,
            } = item.position;
            (item.id, map::project(latitude, longitude))
        })
        .collect();
    let groups = Groups::new(items);
    glister_profiler::profile!(
        "map: {} items grouped at {} levels in {:.2}ms",
        groups.len(),
        usize::from(groups::last_level()) + 1,
        started.elapsed().as_secs_f64() * 1000.0
    );
    groups
}

/// The pictures of a marker that no closer zoom separates, for the window
/// to show: in the group's order, and named after the town nearest to
/// them, when the place index has one.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Spot {
    pub items: Vec<ItemId>,
    pub town: Option<String>,
}

mod imp {
    use super::*;

    /// The markers, drawn over the map's names.
    #[derive(Default)]
    pub struct Markers {
        pub(super) map: glib::WeakRef<MapView>,
        pub(super) groups: RefCell<Option<Rc<Groups>>>,
        /// Each marker drawn, by its count, in the colour and at the
        /// screen's scale they were drawn for.
        pub(super) pictures: RefCell<HashMap<usize, Picture>>,
        pub(super) drawn_for: Cell<Option<([u32; 4], u64)>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Markers {
        const NAME: &'static str = "GlisterMapMarkers";
        type Type = super::Markers;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_css_name("mapmarkers");
            klass.set_accessible_role(gtk::AccessibleRole::Presentation);
        }
    }

    impl ObjectImpl for Markers {}

    impl WidgetImpl for Markers {
        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let markers = self.obj();
            let (Some(map), Some(groups)) = (self.map.upgrade(), self.groups.borrow().clone())
            else {
                return;
            };
            let view = map.view();
            let scale = markers
                .native()
                .and_then(|native| native.surface())
                .map_or_else(
                    || f64::from(markers.scale_factor()),
                    |surface| surface.scale(),
                );
            let (width, height) = (f64::from(markers.width()), f64::from(markers.height()));
            let shows = |(x, y): (f64, f64)| {
                x >= -GROUP_RADIUS
                    && y >= -GROUP_RADIUS
                    && x <= width + GROUP_RADIUS
                    && y <= height + GROUP_RADIUS
            };
            let shown = groups.at(level_at(map.zoom()));
            // The single pictures first, under the groups.
            for single in [true, false] {
                for group in shown.iter().filter(|group| (group.count() == 1) == single) {
                    let at = view.to_pixels(group.point);
                    if shows(at)
                        && let Some(picture) = markers.picture(group.count(), scale)
                    {
                        picture.snapshot(snapshot, at, scale);
                    }
                }
            }
        }
    }
}

glib::wrapper! {
    /// The markers of the map of photos: a layer of its map
    /// ([`MapView::set_layer`]), in the colour its stylesheet gives, the
    /// accent.
    pub struct Markers(ObjectSubclass<imp::Markers>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Markers {
    /// The markers of `map`, which draws them over its names.
    fn new(map: &MapView) -> Self {
        let markers: Self = glib::Object::new();
        markers.imp().map.set(Some(map));
        map.set_layer(Some(&markers));
        markers
    }

    fn set_groups(&self, groups: Rc<Groups>) {
        self.imp().groups.replace(Some(groups));
        self.queue_draw();
    }

    /// The groups shown at the map's zoom.
    fn level(&self) -> Option<(Rc<Groups>, u8)> {
        let groups = self.imp().groups.borrow().clone()?;
        let map = self.imp().map.upgrade()?;
        Some((groups, level_at(map.zoom())))
    }

    /// The marker at a point of the map's widget, if any: the one drawn
    /// on top, as a group's are over single pictures'.
    fn group_at(&self, (x, y): (f64, f64)) -> Option<Group> {
        let (groups, level) = self.level()?;
        let view = self.imp().map.upgrade()?.view();
        let reaches = |group: &Group| {
            let (at_x, at_y) = view.to_pixels(group.point);
            let reach = if group.count() == 1 {
                DOT_REACH
            } else {
                GROUP_RADIUS
            };
            (x - at_x).hypot(y - at_y) <= reach
        };
        let shown = groups.at(level);
        let on_top = |single: bool| {
            shown
                .iter()
                .rev()
                .filter(|group| (group.count() == 1) == single)
                .find(|group| reaches(group))
        };
        on_top(false).or_else(|| on_top(true)).cloned()
    }

    /// The markers in the widget, as drawn: where each is, in pixels, and
    /// how many pictures it holds.
    #[cfg(test)]
    pub fn shown(&self) -> Vec<((f64, f64), usize)> {
        let Some((groups, level)) = self.level() else {
            return Vec::new();
        };
        let Some(map) = self.imp().map.upgrade() else {
            return Vec::new();
        };
        let view = map.view();
        let (width, height) = (f64::from(self.width()), f64::from(self.height()));
        groups
            .at(level)
            .iter()
            .map(|group| (view.to_pixels(group.point), group.count()))
            .filter(|((x, y), _)| (0.0..=width).contains(x) && (0.0..=height).contains(y))
            .collect()
    }

    /// A marker holding `count` pictures, drawn once at the screen's
    /// `scale` in the accent, centred on the origin.
    fn picture(&self, count: usize, scale: f64) -> Option<Picture> {
        let imp = self.imp();
        let accent = self.color();
        let drawn_for = (
            [accent.red(), accent.green(), accent.blue(), accent.alpha()].map(f32::to_bits),
            scale.to_bits(),
        );
        let mut pictures = imp.pictures.borrow_mut();
        // Another accent, theme or screen: drawn again.
        if imp.drawn_for.replace(Some(drawn_for)) != Some(drawn_for)
            || pictures.len() >= PICTURES_KEPT
        {
            pictures.clear();
        }
        if let Some(picture) = pictures.get(&count) {
            return Some(picture.clone());
        }
        let radius = if count == 1 { DOT_RADIUS } else { GROUP_RADIUS } as f32;
        let snapshot = gtk::Snapshot::new();
        let disc = gsk::PathBuilder::new();
        disc.add_circle(&graphene::Point::zero(), radius);
        let disc = disc.to_path();
        snapshot.push_shadow(&[gsk::Shadow::new(
            gdk::RGBA::new(0.0, 0.0, 0.0, 0.4),
            0.0,
            1.0,
            2.5,
        )]);
        snapshot.append_fill(&disc, gsk::FillRule::Winding, &accent);
        snapshot.pop();
        // A white edge: it reads on land and water, in both themes, as
        // the marker of "Set place…".
        let white = gdk::RGBA::WHITE;
        snapshot.append_stroke(&disc, &gsk::Stroke::new(1.6), &white);
        if count > 1 {
            let layout = self.create_pango_layout(Some(&count_label(count)));
            let mut font = self.pango_context().font_description().unwrap_or_default();
            font.set_absolute_size(11.5 * f64::from(pango::SCALE));
            font.set_weight(pango::Weight::Bold);
            layout.set_font_description(Some(&font));
            let (width, height) = layout.pixel_size();
            snapshot.translate(&graphene::Point::new(
                -width as f32 / 2.0,
                -height as f32 / 2.0,
            ));
            snapshot.append_layout(&layout, &white);
        }
        let picture = Picture::of(&snapshot.to_node()?, scale)?;
        pictures.insert(count, picture.clone());
        Some(picture)
    }
}

/// What is told the pictures of a marker no closer zoom separates
/// ([`PhotoMap::connect_spot`]).
type Opened = Box<dyn Fn(Spot)>;

/// The page: the map, its markers, and the panes over it.
pub struct PhotoMap {
    pub widget: GlassFrame,
    pub map: MapView,
    pub markers: Markers,
    /// Says that no picture has a place yet.
    nothing: gtk::Box,
    /// The towns of the place index, once read: they name a spot.
    names: RefCell<Option<Arc<Names>>>,
    /// Whether the map was given what it draws.
    atlas_asked: Cell<bool>,
    /// The latest reading: an earlier one answering late is dropped.
    reading: Cell<u64>,
    /// Whether the map was brought to the items: once, the first time
    /// there are some.
    fitted: Cell<bool>,
    on_spot: RefCell<Option<Opened>>,
}

impl PhotoMap {
    /// The page, whose top `top_inset` pixels lie under the header.
    pub fn new(top_inset: i32) -> Rc<Self> {
        let map = MapView::new();
        map.set_drops_marker(false);
        map.set_insets(0, 0, top_inset, 0);
        let markers = Markers::new(&map);

        let line = gtk::Label::new(Some("No photo or video has a place yet."));
        line.add_css_class("dim-label");
        let nothing = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        nothing.add_css_class("map-readout");
        nothing.append(&line);
        nothing.set_can_target(false);
        nothing.set_visible(false);
        // Under the header: the notes take the bottom.
        nothing.set_halign(gtk::Align::Center);
        nothing.set_valign(gtk::Align::Start);
        nothing.set_margin_top(top_inset + 12);
        let zoom = map_view::zoom_buttons(&map);
        zoom.set_halign(gtk::Align::End);
        zoom.set_valign(gtk::Align::End);
        zoom.set_margin_end(12);
        zoom.set_margin_bottom(14);
        let scale = map_view::scale_bar(&map);
        scale.set_halign(gtk::Align::End);
        scale.set_valign(gtk::Align::End);
        scale.set_margin_end(58);
        scale.set_margin_bottom(16);

        let widget = GlassFrame::new(&map);
        widget.add_pane(&scale, Pane::Clear);
        widget.add_pane(
            &nothing,
            Pane::Frosted {
                corner_radius: LINE_RADIUS,
            },
        );
        widget.add_pane(
            &zoom,
            Pane::Frosted {
                corner_radius: ZOOM_RADIUS,
            },
        );
        let page = Rc::new(Self {
            widget,
            map,
            markers,
            nothing,
            names: RefCell::default(),
            atlas_asked: Cell::new(false),
            reading: Cell::new(0),
            fitted: Cell::new(false),
            on_spot: RefCell::default(),
        });
        let weak = Rc::downgrade(&page);
        page.map.connect_clicked(move |at| {
            if let Some(page) = weak.upgrade() {
                page.clicked(at);
            }
        });
        // A marker shows it takes a click.
        let motion = gtk::EventControllerMotion::new();
        let weak = Rc::downgrade(&page);
        motion.connect_motion(move |_, x, y| {
            if let Some(page) = weak.upgrade() {
                let cursor = page.markers.group_at((x, y)).map(|_| "pointer");
                page.map.set_cursor_from_name(cursor);
            }
        });
        page.map.add_controller(motion);
        page
    }

    /// Calls `spot` with the pictures of a marker clicked that no closer
    /// zoom separates.
    pub fn connect_spot(&self, spot: impl Fn(Spot) + 'static) {
        self.on_spot.replace(Some(Box::new(spot)));
    }

    /// Whether the map still needs what it draws; asked once.
    pub fn wants_atlas(&self) -> bool {
        !self.atlas_asked.replace(true)
    }

    /// Gives the map what it draws, and the towns that name a spot.
    pub fn set_atlas(&self, atlas: Atlas) {
        self.names.replace(atlas.names.clone());
        self.map.set_atlas(atlas.outlines, atlas.names);
    }

    /// Starts a reading of the items: the number to give
    /// [`Self::show`] with them.
    pub fn start_reading(&self) -> u64 {
        let reading = self.reading.get() + 1;
        self.reading.set(reading);
        reading
    }

    /// Shows `groups`, read by `reading`, unless a later reading started.
    /// The first time there are items, the map shows them all; without
    /// any, it shows the world, and a line says so. Whether they were
    /// shown.
    pub fn show(&self, reading: u64, groups: Groups) -> bool {
        if reading != self.reading.get() {
            return false;
        }
        let bounds = groups.bounds(None);
        self.nothing.set_visible(bounds.is_none());
        match bounds {
            Some((north_west, south_east)) if !self.fitted.replace(true) => {
                let corner = |(x, y): (f64, f64)| {
                    let (latitude, longitude) = map::unproject(x, y);
                    Position {
                        latitude,
                        longitude,
                    }
                };
                self.map
                    .show_places(&[corner(north_west), corner(south_east)]);
            }
            Some(_) => {}
            // The last ones are gone: the next ones will come into view.
            None if self.fitted.replace(false) => self.map.show_world(),
            None => {}
        }
        self.markers.set_groups(Rc::new(groups));
        true
    }

    /// A click on the map at `at`: on a marker, it zooms in on its
    /// pictures, or gives them as a spot when no closer zoom separates
    /// them.
    fn clicked(&self, at: (f64, f64)) {
        let Some(group) = self.markers.group_at(at) else {
            return;
        };
        let Some((groups, _)) = self.markers.level() else {
            return;
        };
        let (latitude, longitude) = map::unproject(group.point.0, group.point.1);
        let closest = level_at(map::zoom_for(CLOSEST_METRES_PER_PIXEL, latitude));
        if groups.separates(&group, closest)
            && let Some((north_west, south_east)) = groups.bounds(Some(&group))
        {
            self.map.zoom_into(north_west, south_east);
            return;
        }
        let town = self.names.borrow().as_ref().and_then(|names| {
            names
                .places()
                .nearest(latitude, longitude)
                .map(|place| place.name.to_owned())
        });
        let spot = Spot {
            items: groups.items(&group).to_vec(),
            town,
        };
        if let Some(on_spot) = self.on_spot.borrow().as_ref() {
            on_spot(spot);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_shorten_past_a_thousand_and_never_round_up() {
        let labels: Vec<String> = [2, 999, 1_000, 1_099, 1_100, 1_999, 9_999, 10_000, 12_345]
            .into_iter()
            .map(count_label)
            .collect();
        assert_eq!(
            labels,
            ["2", "999", "1k", "1k", "1.1k", "1.9k", "9.9k", "10k", "12k"]
        );
    }
}
