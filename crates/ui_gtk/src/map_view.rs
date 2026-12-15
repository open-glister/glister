// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The map that pans and zooms, with one marker to drop and drag
//! ([`MapView`]): Glister's own, offline. It draws the outlines of
//! `glister_places::map` (land, built-up areas, lakes, rivers, borders)
//! and, over them, the names of areas and the towns of the place index,
//! each from the zoom it was given once: nothing is decided for a frame,
//! so nothing flickers while panning.
//!
//! The view is a point of the map ([`map::project`]) shown in the middle
//! of the part of the widget nothing covers ([`MapView::set_insets`]),
//! and a zoom. Dragging pans, the wheel or a pinch zooms about the
//! pointer, a click drops the marker, and dragging the marker moves it.
//! With the focus, the arrows move the marker, `+` and `-` zoom on it,
//! and the map follows it near an edge. A pinch and a touchpad zoom as
//! the fingers move; a notch of the wheel, the zoom buttons and the keys
//! ease to their zoom in a moment ([`ZOOM_EASING`]).
//!
//! The outlines are drawn ahead into tiles on threads of their own
//! ([`tiles`]), at the level of detail of the zoom. The names and the
//! dots are drawn once into pictures ([`Picture`]), placed over the tiles
//! each frame, under the marker. The colours are fixed
//! for each theme ([`Palette`]): water is a quiet blue-grey, and the
//! accent is the marker's alone.
//!
//! The map sits under frosted panels, as the grid under the header: a
//! [`crate::glass::GlassFrame`] holds it, and what goes over it
//! ([`zoom_buttons`], [`scale_bar`], a host's own panels) are its panes.
//!
//! A host may draw on the map itself, over the names and under the
//! marker, with a widget of its own ([`MapView::set_layer`]): the map of
//! photos draws its markers so. Without the marker, as there, a click is
//! only told ([`MapView::connect_clicked`]) and the arrows pan the map.

mod tiles;

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    sync::Arc,
    time::Duration,
};

use glister_places::map::{self, HEIGHT, LabelKind, Names, Outlines, TownSize, level_at};
use gtk::{gdk, glib, graphene, gsk, pango, prelude::*, subclass::prelude::*};

use crate::source::Position;

/// The metres of ground a pixel covers when the map is brought to a
/// place: a town and its surroundings.
pub const PLACE_METRES_PER_PIXEL: f64 = 120.0;

/// The closest the map zooms: the outlines have nothing finer to show.
pub const CLOSEST_METRES_PER_PIXEL: f64 = 60.0;

/// How far the arrows move the marker, and with Shift, in pixels.
const STEP: f64 = 10.0;
const FINE_STEP: f64 = 1.0;

/// How many times further the arrows pan a map without the marker than
/// they move the marker: 64 pixels, and 6.4 with Shift.
const PAN_PER_STEP: f64 = 6.4;

/// How near an edge of the view the marker moved by the keyboard gets
/// before the map follows it, in pixels.
const EDGE: f64 = 48.0;

/// A press that moves less than this is a click, in pixels.
const CLICK_REACH: f64 = 4.0;

/// How much a notch of the wheel zooms.
const WHEEL_ZOOM: f64 = 0.5;

/// How much surface a touchpad scrolls to zoom by one, in pixels.
const SCROLL_PER_ZOOM: f64 = 120.0;

/// How long a notch of the wheel, a zoom button or a key takes to zoom.
pub(crate) const ZOOM_EASING: Duration = Duration::from_millis(200);

/// A zoom easing to its target ([`MapView::ease_zoom`]).
#[derive(Clone, Copy, Debug)]
struct Easing {
    from: f64,
    to: f64,
    /// The frame time it started at: its first frame's, or the last
    /// frame's when it goes on from another easing.
    started: Option<i64>,
    /// The point of the widget that stays still.
    about: (f64, f64),
}

/// The colours of the map in one theme.
struct Palette {
    water: gdk::RGBA,
    land: gdk::RGBA,
    built_up: gdk::RGBA,
    coast: gdk::RGBA,
    river: gdk::RGBA,
    border: gdk::RGBA,
    division: gdk::RGBA,
    town: gdk::RGBA,
    name: gdk::RGBA,
    halo: gdk::RGBA,
    area: gdk::RGBA,
    water_name: gdk::RGBA,
}

/// An opaque colour from its `0xRRGGBB`.
const fn rgb(colour: u32) -> gdk::RGBA {
    gdk::RGBA::new(
        ((colour >> 16) & 0xff) as f32 / 255.0,
        ((colour >> 8) & 0xff) as f32 / 255.0,
        (colour & 0xff) as f32 / 255.0,
        1.0,
    )
}

const LIGHT: Palette = Palette {
    water: rgb(0xd9_e6f2),
    land: rgb(0xf7_f6f3),
    built_up: rgb(0xe9_e6df),
    coast: rgb(0x9f_b6cc),
    river: rgb(0x8f_b0d0),
    border: rgb(0x7c_7c86),
    division: rgb(0xc3_c3cb),
    town: rgb(0x4a_4a52),
    name: rgb(0x26_262b),
    halo: gdk::RGBA::new(0.969, 0.965, 0.953, 0.85),
    area: rgb(0x8d_8d98),
    water_name: rgb(0x5b_7fa3),
};

const DARK: Palette = Palette {
    water: rgb(0x14_1d27),
    land: rgb(0x2b_2b30),
    built_up: rgb(0x37_373d),
    coast: rgb(0x3d_566f),
    river: rgb(0x3f_6187),
    border: rgb(0x8a_8a94),
    division: rgb(0x47_474f),
    town: rgb(0xc9_c9d1),
    name: rgb(0xec_ecef),
    halo: gdk::RGBA::new(0.169, 0.169, 0.188, 0.85),
    area: rgb(0x7d_7d88),
    water_name: rgb(0x6f_93b8),
};

/// The view: where the map is in the widget.
#[derive(Clone, Copy, Debug)]
pub(crate) struct View {
    /// How many pixels wide the world is.
    scale: f64,
    /// Where the map's north-west corner is in the widget, in pixels.
    origin: (f64, f64),
}

impl View {
    pub(crate) fn to_pixels(self, (x, y): (f64, f64)) -> (f64, f64) {
        (
            x * self.scale + self.origin.0,
            y * self.scale + self.origin.1,
        )
    }

    pub(crate) fn to_map(self, (x, y): (f64, f64)) -> (f64, f64) {
        (
            (x - self.origin.0) / self.scale,
            (y - self.origin.1) / self.scale,
        )
    }
}

/// What a press that moves does.
#[derive(Clone, Copy, Debug)]
enum Drag {
    /// Pans the map, from this centre.
    Pan((f64, f64)),
    /// Moves the marker, whose tip is this far from the pointer.
    Marker((f64, f64)),
}

/// What the view is to show once the widget has a size.
#[derive(Clone, Copy, Debug)]
enum Fit {
    World,
    /// The part of the map between two corners.
    Bounds((f64, f64), (f64, f64)),
}

/// The font of a name on the map.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Lettering {
    Town(TownSize),
    Area(LabelKind),
}

impl Lettering {
    /// Its size in pixels, its weight, and the space between its letters
    /// in ems.
    fn font(self) -> (f64, pango::Weight, f64) {
        match self {
            Self::Town(TownSize::City) => (12.5, pango::Weight::Bold, 0.0),
            Self::Town(TownSize::Large) => (11.5, pango::Weight::Semibold, 0.0),
            Self::Town(TownSize::Small) => (10.5, pango::Weight::Normal, 0.0),
            Self::Area(LabelKind::Country) => (11.0, pango::Weight::Semibold, 0.22),
            Self::Area(LabelKind::Region) => (9.5, pango::Weight::Normal, 0.16),
            Self::Area(LabelKind::Water) => (10.5, pango::Weight::Normal, 0.0),
        }
    }
}

/// A drawing made once into pixels of the screen: one picture is far
/// less work for each frame than the letters of a name and their halo,
/// or the edge of a dot.
#[derive(Clone, Debug)]
pub(crate) struct Picture {
    texture: gdk::Texture,
    /// Where its corner is from the drawing's origin, in pixels of the
    /// screen.
    corner: (f64, f64),
}

impl Picture {
    /// What `node` draws, on a screen of `scale`.
    pub(crate) fn of(node: &gsk::RenderNode, scale: f64) -> Option<Self> {
        let bounds = node.bounds();
        let left = (f64::from(bounds.x()) * scale).floor();
        let top = (f64::from(bounds.y()) * scale).floor();
        let right = (f64::from(bounds.x() + bounds.width()) * scale).ceil();
        let bottom = (f64::from(bounds.y() + bounds.height()) * scale).ceil();
        let (width, height) = ((right - left) as i32, (bottom - top) as i32);
        if width <= 0 || height <= 0 {
            return None;
        }
        let mut surface =
            gtk::cairo::ImageSurface::create(gtk::cairo::Format::ARgb32, width, height).ok()?;
        {
            let cairo = gtk::cairo::Context::new(&surface).ok()?;
            cairo.translate(-left, -top);
            cairo.scale(scale, scale);
            node.draw(&cairo);
        }
        surface.flush();
        let stride = surface.stride() as usize;
        let pixels = glib::Bytes::from_owned(surface.data().ok()?.to_vec());
        let texture = gdk::MemoryTexture::new(
            width,
            height,
            gdk::MemoryFormat::B8g8r8a8Premultiplied,
            &pixels,
            stride,
        );
        Some(Self {
            texture: texture.upcast(),
            corner: (left, top),
        })
    }

    /// Draws it with the drawing's origin at a point of the widget, on a
    /// pixel of the screen, so that it shows as it was made.
    pub(crate) fn snapshot(&self, snapshot: &gtk::Snapshot, (x, y): (f64, f64), scale: f64) {
        let left = ((x * scale).round() + self.corner.0) / scale;
        let top = ((y * scale).round() + self.corner.1) / scale;
        let bounds = graphene::Rect::new(
            left as f32,
            top as f32,
            (f64::from(self.texture.width()) / scale) as f32,
            (f64::from(self.texture.height()) / scale) as f32,
        );
        snapshot.append_texture(&self.texture, &bounds);
    }
}

/// A name written ([`MapView`]'s `written`).
#[derive(Clone, Debug)]
struct Written {
    /// The text, its top-left corner at the origin, and its halo.
    picture: Picture,
    /// The size of the text, in pixels of the widget.
    size: (f64, f64),
    /// The last frame it was drawn in.
    drawn: u64,
}

/// How many written names are kept: a few views' worth.
const WRITTEN_KEPT: usize = 512;

/// What is told where the marker was put ([`MapView::connect_marker_moved`]).
type MarkerMoved = Box<dyn Fn(Position)>;

/// What is told where the map was clicked ([`MapView::connect_clicked`]).
type Clicked = Box<dyn Fn((f64, f64))>;

/// The marker's size, and where its tip is in it.
const PIN_SIZE: (i32, i32) = (40, 52);
const PIN_TIP: (f32, f32) = (20.0, 46.0);

/// How far the marker lifts while it is dragged.
const PIN_LIFT: f32 = 8.0;

mod pin_imp {
    use super::*;

    /// The marker: a pin whose tip is the position, in the widget's
    /// colour, which the stylesheet makes the accent, with a white edge so
    /// it reads on land and water in both themes.
    #[derive(Default)]
    pub struct Pin {
        /// Lifted off the map: being dragged.
        pub(super) lifted: Cell<bool>,
        /// The map has the keyboard's focus.
        pub(super) focused: Cell<bool>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Pin {
        const NAME: &'static str = "GlisterMapPin";
        type Type = super::Pin;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_css_name("mappin");
            klass.set_accessible_role(gtk::AccessibleRole::Presentation);
        }
    }

    impl ObjectImpl for Pin {}

    impl WidgetImpl for Pin {
        fn measure(&self, orientation: gtk::Orientation, _for_size: i32) -> (i32, i32, i32, i32) {
            let size = if orientation == gtk::Orientation::Horizontal {
                PIN_SIZE.0
            } else {
                PIN_SIZE.1
            };
            (size, size, -1, -1)
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let accent = self.obj().color();
            let white = gdk::RGBA::WHITE;
            let lifted = self.lifted.get();
            snapshot.translate(&graphene::Point::new(PIN_TIP.0, PIN_TIP.1));
            // Where it stands, or will land.
            let ground = gsk::PathBuilder::new();
            if lifted {
                ground.add_circle(&graphene::Point::zero(), 2.6);
                let ground = ground.to_path();
                snapshot.append_fill(&ground, gsk::FillRule::Winding, &accent);
                snapshot.append_stroke(&ground, &gsk::Stroke::new(1.0), &white);
            } else {
                ground.add_rounded_rect(&gsk::RoundedRect::from_rect(
                    graphene::Rect::new(-4.5, -1.8, 9.0, 3.6),
                    1.8,
                ));
                snapshot.append_fill(
                    &ground.to_path(),
                    gsk::FillRule::Winding,
                    &gdk::RGBA::new(0.0, 0.0, 0.0, 0.32),
                );
            }
            if lifted {
                snapshot.translate(&graphene::Point::new(0.0, -PIN_LIFT));
            }
            let body = gsk::Path::parse(
                "M0,0C-3,-6.5 -9,-11.5 -9,-20A9,9 0 1 1 9,-20C9,-11.5 3,-6.5 0,0Z",
            )
            .expect("the pin's shape is a path");
            let shadow = if lifted {
                gsk::Shadow::new(gdk::RGBA::new(0.0, 0.0, 0.0, 0.35), 0.0, 7.0, 5.0)
            } else {
                gsk::Shadow::new(gdk::RGBA::new(0.0, 0.0, 0.0, 0.45), 0.0, 1.0, 1.5)
            };
            snapshot.push_shadow(&[shadow]);
            snapshot.append_fill(&body, gsk::FillRule::Winding, &accent);
            snapshot.append_stroke(&body, &gsk::Stroke::new(1.6), &white);
            snapshot.pop();
            let head = graphene::Point::new(0.0, -20.0);
            let eye = gsk::PathBuilder::new();
            eye.add_circle(&head, 3.4);
            snapshot.append_fill(&eye.to_path(), gsk::FillRule::Winding, &white);
            if self.focused.get() {
                let ring = gsk::PathBuilder::new();
                ring.add_circle(&head, 13.0);
                snapshot.append_stroke(&ring.to_path(), &gsk::Stroke::new(2.2), &accent);
            }
        }
    }
}

glib::wrapper! {
    /// The map's marker, which the map places and moves.
    pub struct Pin(ObjectSubclass<pin_imp::Pin>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

mod imp {
    use super::*;

    pub struct MapView {
        /// The outlines drawn ahead, once the map has them.
        pub(super) tiles: RefCell<Option<tiles::Tiles>>,
        /// The towns and the names of areas, once the map has them.
        pub(super) names: RefCell<Option<Arc<Names>>>,
        /// The point of the map in the middle of the part of the widget
        /// nothing covers.
        pub(super) centre: Cell<(f64, f64)>,
        pub(super) zoom: Cell<f64>,
        /// What the view is to show once the widget has a size.
        pub(super) fit: Cell<Option<Fit>>,
        /// How much of each side panels cover: left, right, top, bottom.
        pub(super) insets: Cell<[f64; 4]>,
        /// Where the marker is on the map.
        pub(super) marker: Cell<Option<(f64, f64)>>,
        pub(super) pin: Pin,
        pub(super) drag: Cell<Option<Drag>>,
        /// Where the press under way started, in the widget.
        pub(super) pressed: Cell<(f64, f64)>,
        /// Where the pointer is, over the map.
        pub(super) pointer: Cell<Option<(f64, f64)>>,
        /// The zoom a pinch started at.
        pub(super) pinch_from: Cell<f64>,
        /// The zoom easing to its target, and the callback that moves it
        /// each frame.
        pub(super) easing: Cell<Option<Easing>>,
        pub(super) easing_tick: RefCell<Option<gtk::TickCallbackId>>,
        /// The names written lately and the towns' dots, in the theme
        /// and at the scale they were made in.
        pub(super) written: RefCell<HashMap<(Lettering, u32, bool, u64), Written>>,
        pub(super) dots: RefCell<HashMap<(TownSize, bool, u64), Picture>>,
        /// How many frames the map has drawn.
        pub(super) frames: Cell<u64>,
        pub(super) on_marker_moved: RefCell<Option<MarkerMoved>>,
        pub(super) on_view_changed: RefCell<Option<Box<dyn Fn()>>>,
        pub(super) on_activated: RefCell<Option<Box<dyn Fn()>>>,
        /// What a host draws over the names, filling the map.
        pub(super) layer: RefCell<Option<gtk::Widget>>,
        /// Whether a click drops the marker and the arrows move it.
        pub(super) drops_marker: Cell<bool>,
        pub(super) on_clicked: RefCell<Option<Clicked>>,
    }

    impl Default for MapView {
        fn default() -> Self {
            Self {
                tiles: RefCell::default(),
                names: RefCell::default(),
                centre: Cell::new((0.5, HEIGHT / 2.0)),
                zoom: Cell::new(0.0),
                fit: Cell::new(Some(Fit::World)),
                insets: Cell::default(),
                marker: Cell::default(),
                pin: glib::Object::new(),
                drag: Cell::default(),
                pressed: Cell::default(),
                pointer: Cell::default(),
                pinch_from: Cell::default(),
                easing: Cell::default(),
                easing_tick: RefCell::default(),
                written: RefCell::default(),
                dots: RefCell::default(),
                frames: Cell::default(),
                on_marker_moved: RefCell::default(),
                on_view_changed: RefCell::default(),
                on_activated: RefCell::default(),
                layer: RefCell::default(),
                drops_marker: Cell::new(true),
                on_clicked: RefCell::default(),
            }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for MapView {
        const NAME: &'static str = "GlisterMapView";
        type Type = super::MapView;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_css_name("placemap");
            klass.set_accessible_role(gtk::AccessibleRole::Application);
        }
    }

    impl ObjectImpl for MapView {
        fn constructed(&self) {
            self.parent_constructed();
            let map = self.obj();
            map.set_focusable(true);
            map.set_overflow(gtk::Overflow::Hidden);
            map.update_property(&[gtk::accessible::Property::Label("Map")]);
            self.pin.set_can_target(false);
            self.pin.set_visible(false);
            self.pin.set_parent(&*map);
            map.add_controllers();
        }

        fn dispose(&self) {
            self.pin.unparent();
            if let Some(layer) = self.layer.take() {
                layer.unparent();
            }
        }
    }

    impl WidgetImpl for MapView {
        fn size_allocate(&self, width: i32, height: i32, _baseline: i32) {
            if width > 0
                && height > 0
                && let Some(fit) = self.fit.take()
            {
                self.obj().fit(fit);
            }
            // Over the whole map, and drawn again for the view.
            if let Some(layer) = self.layer.borrow().as_ref() {
                layer.allocate(width, height, -1, None);
                layer.queue_draw();
            }
            if let Some(marker) = self.marker.get() {
                let (x, y) = self.obj().view().to_pixels(marker);
                let corner = graphene::Point::new(x as f32 - PIN_TIP.0, y as f32 - PIN_TIP.1);
                self.pin.allocate(
                    PIN_SIZE.0,
                    PIN_SIZE.1,
                    -1,
                    Some(gsk::Transform::new().translate(&corner)),
                );
            }
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let map = self.obj();
            let (width, height) = (map.width() as f32, map.height() as f32);
            if width <= 0.0 || height <= 0.0 {
                return;
            }
            let palette = map.palette();
            let bounds = graphene::Rect::new(0.0, 0.0, width, height);
            snapshot.append_color(&palette.water, &bounds);
            let view = map.view();
            // How many pixels of the screen a pixel of the widget is.
            let scale = map
                .native()
                .and_then(|native| native.surface())
                .map_or_else(|| f64::from(map.scale_factor()), |surface| surface.scale());
            if let Some(tiles) = self.tiles.borrow_mut().as_mut() {
                tiles.snapshot(
                    snapshot,
                    (map.zoom(), view.origin),
                    (f64::from(width), f64::from(height)),
                    scale,
                    palette,
                );
            }
            if let Some(names) = self.names.borrow().as_ref() {
                map.snapshot_names(snapshot, names, view, (palette, scale));
            }
            if let Some(layer) = self.layer.borrow().as_ref() {
                map.snapshot_child(layer, snapshot);
            }
            if self.pin.is_visible() {
                map.snapshot_child(&self.pin, snapshot);
            }
        }

        fn system_setting_changed(&self, settings: &gtk::SystemSetting) {
            self.parent_system_setting_changed(settings);
            // The names were laid out in the font that was.
            self.written.borrow_mut().clear();
        }
    }
}

glib::wrapper! {
    /// The map, with its marker.
    pub struct MapView(ObjectSubclass<imp::MapView>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Default for MapView {
    fn default() -> Self {
        Self::new()
    }
}

impl MapView {
    /// A map of the whole world, without outlines or names until
    /// [`Self::set_atlas`] gives them, and without marker.
    pub fn new() -> Self {
        glib::Object::new()
    }

    /// Gives the map what it draws: the outlines, and the towns with the
    /// names of areas, either absent when its file is not installed.
    pub fn set_atlas(&self, outlines: Option<Arc<Outlines>>, names: Option<Arc<Names>>) {
        let imp = self.imp();
        let tiles = outlines.as_ref().map(|outlines| {
            let (tiles, drawn) = tiles::Tiles::new(Arc::clone(outlines));
            let map = self.downgrade();
            glib::spawn_future_local(async move {
                while let Ok(drawn) = drawn.recv().await {
                    let Some(map) = map.upgrade() else {
                        return;
                    };
                    let added = map
                        .imp()
                        .tiles
                        .borrow_mut()
                        .as_mut()
                        .is_some_and(|tiles| tiles.add(drawn));
                    if added {
                        map.queue_draw();
                    }
                }
            });
            tiles
        });
        imp.tiles.replace(tiles);
        imp.names.replace(names);
        imp.written.borrow_mut().clear();
        self.queue_draw();
    }

    /// Says how much of each side of the map panels cover, in pixels: a
    /// place the map is brought to shows in the middle of the rest.
    pub fn set_insets(&self, left: i32, right: i32, top: i32, bottom: i32) {
        self.imp()
            .insets
            .set([left, right, top, bottom].map(f64::from));
        self.queue_allocate();
    }

    /// Shows the whole world.
    pub fn show_world(&self) {
        self.show(Fit::World);
    }

    /// Brings the map to a place, at [`PLACE_METRES_PER_PIXEL`].
    pub fn show_place(&self, place: Position) {
        self.stop_easing();
        let imp = self.imp();
        imp.fit.set(None);
        imp.zoom
            .set(map::zoom_for(PLACE_METRES_PER_PIXEL, place.latitude));
        imp.centre
            .set(map::project(place.latitude, place.longitude));
        self.view_changed();
    }

    /// Shows the part of the world that holds `places`, no closer than
    /// [`Self::show_place`] shows one; the whole world for none.
    pub fn show_places(&self, places: &[Position]) {
        let points = places
            .iter()
            .map(|place| map::project(place.latitude, place.longitude));
        let corners = points.fold(None, |corners, (x, y)| match corners {
            None => Some(((x, y), (x, y))),
            Some(((west, north), (east, south))) => {
                Some(((x.min(west), y.min(north)), (x.max(east), y.max(south))))
            }
        });
        self.show(match corners {
            Some((north_west, south_east)) => Fit::Bounds(north_west, south_east),
            None => Fit::World,
        });
    }

    fn show(&self, fit: Fit) {
        if self.width() > 0 && self.height() > 0 {
            self.fit(fit);
        } else {
            self.imp().fit.set(Some(fit));
        }
    }

    /// Puts the marker at a place, or takes it away.
    pub fn set_marker(&self, place: Option<Position>) {
        let imp = self.imp();
        imp.marker
            .set(place.map(|place| map::project(place.latitude, place.longitude)));
        imp.pin.set_visible(place.is_some());
        self.queue_allocate();
    }

    /// Where the marker is.
    pub fn marker(&self) -> Option<Position> {
        self.imp().marker.get().map(|(x, y)| {
            let (latitude, longitude) = map::unproject(x, y);
            Position {
                latitude,
                longitude,
            }
        })
    }

    /// Calls `moved` with the marker's place whenever the pointer or the
    /// keyboard puts it somewhere: not for [`Self::set_marker`].
    pub fn connect_marker_moved(&self, moved: impl Fn(Position) + 'static) {
        self.imp().on_marker_moved.replace(Some(Box::new(moved)));
    }

    /// Calls `changed` whenever the map shows another part of the world,
    /// in place of the one before: [`scale_bar`] takes it.
    pub fn connect_view_changed(&self, changed: impl Fn() + 'static) {
        self.imp().on_view_changed.replace(Some(Box::new(changed)));
    }

    /// Calls `activated` when Enter is pressed on the map.
    pub fn connect_activated(&self, activated: impl Fn() + 'static) {
        self.imp().on_activated.replace(Some(Box::new(activated)));
    }

    /// Draws `layer` over the names and under the marker, over the whole
    /// map: it places what it draws with [`Self::view`], and is drawn
    /// again whenever the view changes. It takes no pointer: a click on
    /// it is the map's ([`Self::connect_clicked`]).
    pub fn set_layer(&self, layer: Option<&impl IsA<gtk::Widget>>) {
        let imp = self.imp();
        if let Some(old) = imp.layer.take() {
            old.unparent();
        }
        if let Some(layer) = layer {
            layer.set_can_target(false);
            // Before the marker: under it for the focus and the pointer.
            layer.insert_before(self, Some(&imp.pin));
            imp.layer.replace(Some(layer.clone().upcast()));
        }
        self.queue_allocate();
    }

    /// Whether a click drops the marker and the arrows move it, as in
    /// "Set place…" (the default). Without, the arrows pan the map, and a
    /// click is only told ([`Self::connect_clicked`]).
    pub fn set_drops_marker(&self, drops: bool) {
        self.imp().drops_marker.set(drops);
    }

    /// Calls `clicked` with the point of the widget where the map is
    /// clicked: pressed and released without moving, off the marker.
    pub fn connect_clicked(&self, clicked: impl Fn((f64, f64)) + 'static) {
        self.imp().on_clicked.replace(Some(Box::new(clicked)));
    }

    /// Zooms in on the part of the map between two corners of the map
    /// ([`map::project`]), as close as fits it with room around but at
    /// least once closer, and no closer than the closest zoom, easing as
    /// the wheel does ([`Self::ease_zoom`]), about the point that brings
    /// the part's middle to the middle of the view. A zoom still easing
    /// stops where it is first.
    pub fn zoom_into(&self, (west, north): (f64, f64), (east, south): (f64, f64)) {
        self.stop_easing();
        let middle = ((west + east) / 2.0, (north + south) / 2.0);
        let (width, height) = self.clear_size();
        let fits = 0.7 * (width / (east - west)).min(height / (south - north));
        let (latitude, _) = map::unproject(middle.0, middle.1);
        let zoom = (fits / 256.0)
            .log2()
            .max(self.zoom() + 1.0)
            .min(map::zoom_for(CLOSEST_METRES_PER_PIXEL, latitude));
        let (from, to) = (self.view().to_pixels(middle), self.middle());
        if zoom <= self.zoom() {
            // As close as it goes already: the part comes to the middle.
            self.pan_by(to.0 - from.0, to.1 - from.1);
            return;
        }
        // Zoomed by `grows` about `about`, which stays where it is, the
        // part's middle goes from `from` to `to`.
        let grows = (zoom - self.zoom()).exp2();
        let about = (
            (grows * from.0 - to.0) / (grows - 1.0),
            (grows * from.1 - to.1) / (grows - 1.0),
        );
        self.ease_zoom(zoom - self.zoom(), about);
    }

    /// The zoom: the world is `256 × 2^zoom` pixels wide.
    pub fn zoom(&self) -> f64 {
        self.imp().zoom.get()
    }

    /// The place in the middle of the part of the map nothing covers.
    pub fn centre(&self) -> Position {
        let (x, y) = self.imp().centre.get();
        let (latitude, longitude) = map::unproject(x, y);
        Position {
            latitude,
            longitude,
        }
    }

    /// The metres of ground a pixel covers in the middle of the view.
    pub fn metres_per_pixel(&self) -> f64 {
        map::metres_per_pixel(self.zoom(), self.centre().latitude)
    }

    /// Zooms by `zooms` (one doubles every length) about the marker when
    /// it is in view, else about the middle of the view, easing to it
    /// ([`Self::ease_zoom`]).
    pub fn zoom_by(&self, zooms: f64) {
        let about = self
            .marker_pixels()
            .filter(|&(x, y)| {
                x >= 0.0
                    && y >= 0.0
                    && x <= f64::from(self.width())
                    && y <= f64::from(self.height())
            })
            .unwrap_or_else(|| self.middle());
        self.ease_zoom(zooms, about);
    }

    /// Zooms by `zooms` in [`ZOOM_EASING`], fast then slowing down, the
    /// point of the widget at `about` staying still. A zoom still easing
    /// goes on from where it is to its target and `zooms` more: notches of
    /// the wheel add up. At once when the desktop wants no animation, or
    /// while the map is not shown.
    fn ease_zoom(&self, zooms: f64, about: (f64, f64)) {
        let imp = self.imp();
        let (widest, closest) = self.zoom_limits();
        let target = imp.easing.get().map_or(self.zoom(), |easing| easing.to) + zooms;
        let target = target.clamp(widest, closest);
        if !self.settings().is_gtk_enable_animations() || !self.is_mapped() {
            self.stop_easing();
            self.zoom_about(target, about);
            return;
        }
        // Going on from the last frame when easing already: the zoom does
        // not stand still for a frame at each notch.
        let started = imp
            .easing
            .get()
            .and_then(|_| self.frame_clock())
            .map(|clock| clock.frame_time());
        imp.easing.set(Some(Easing {
            from: self.zoom(),
            to: target,
            started,
            about,
        }));
        if imp.easing_tick.borrow().is_none() {
            let tick = self.add_tick_callback(|map, clock| map.ease_frame(clock.frame_time()));
            imp.easing_tick.replace(Some(tick));
        }
    }

    /// Moves the zoom easing to where it is at the frame time `now`.
    fn ease_frame(&self, now: i64) -> glib::ControlFlow {
        let imp = self.imp();
        let Some(mut easing) = imp.easing.get() else {
            imp.easing_tick.take();
            return glib::ControlFlow::Break;
        };
        let started = *easing.started.get_or_insert(now);
        let progress = ((now - started) as f64 / ZOOM_EASING.as_micros() as f64).min(1.0);
        let eased = 1.0 - (1.0 - progress).powi(3);
        self.zoom_about(
            easing.from + (easing.to - easing.from) * eased,
            easing.about,
        );
        if progress < 1.0 {
            imp.easing.set(Some(easing));
            return glib::ControlFlow::Continue;
        }
        imp.easing.set(None);
        imp.easing_tick.take();
        glib::ControlFlow::Break
    }

    /// Leaves the zoom easing where it is: the pointer, the fingers or
    /// another view take over.
    fn stop_easing(&self) {
        let imp = self.imp();
        imp.easing.set(None);
        if let Some(tick) = imp.easing_tick.take() {
            tick.remove();
        }
    }

    /// Where a place is in the widget, in pixels.
    pub fn pixels_of(&self, place: Position) -> (f64, f64) {
        self.view()
            .to_pixels(map::project(place.latitude, place.longitude))
    }

    /// Pans the map by a distance in pixels: what was at a point shows
    /// that far from it.
    pub fn pan_by(&self, dx: f64, dy: f64) {
        let scale = self.view().scale;
        let (x, y) = self.imp().centre.get();
        self.imp().centre.set((x - dx / scale, y - dy / scale));
        self.view_changed();
    }

    fn marker_pixels(&self) -> Option<(f64, f64)> {
        self.imp()
            .marker
            .get()
            .map(|marker| self.view().to_pixels(marker))
    }

    /// The middle of the part of the widget nothing covers, in pixels.
    fn middle(&self) -> (f64, f64) {
        let [left, right, top, bottom] = self.imp().insets.get();
        (
            left + (f64::from(self.width()) - left - right) / 2.0,
            top + (f64::from(self.height()) - top - bottom) / 2.0,
        )
    }

    /// The size of the part of the widget nothing covers, in pixels.
    fn clear_size(&self) -> (f64, f64) {
        let [left, right, top, bottom] = self.imp().insets.get();
        (
            (f64::from(self.width()) - left - right).max(1.0),
            (f64::from(self.height()) - top - bottom).max(1.0),
        )
    }

    /// The view: where the map's points are in the widget.
    pub(crate) fn view(&self) -> View {
        let scale = map::world_pixels(self.zoom());
        let (x, y) = self.imp().centre.get();
        let (middle_x, middle_y) = self.middle();
        View {
            scale,
            origin: (middle_x - x * scale, middle_y - y * scale),
        }
    }

    /// The zoom at which the whole world fits the part nothing covers:
    /// the widest view.
    fn widest_zoom(&self) -> f64 {
        let (width, height) = self.clear_size();
        (width.min(height / HEIGHT) / 256.0).log2()
    }

    fn fit(&self, fit: Fit) {
        self.stop_easing();
        let imp = self.imp();
        match fit {
            Fit::World => {
                imp.centre.set((0.5, HEIGHT / 2.0));
                imp.zoom.set(self.widest_zoom());
            }
            Fit::Bounds((west, north), (east, south)) => {
                let centre = ((west + east) / 2.0, (north + south) / 2.0);
                let (latitude, _) = map::unproject(centre.0, centre.1);
                // The places keep clear of the edges.
                let (width, height) = self.clear_size();
                let scale = 0.7 * (width / (east - west)).min(height / (south - north));
                let closest = map::zoom_for(PLACE_METRES_PER_PIXEL, latitude);
                imp.centre.set(centre);
                imp.zoom.set((scale / 256.0).log2().min(closest));
            }
        }
        self.view_changed();
    }

    /// The widest zoom and the closest, at the middle of the view.
    fn zoom_limits(&self) -> (f64, f64) {
        let (x, y) = self.imp().centre.get();
        let (latitude, _) = map::unproject(x, y);
        let closest = map::zoom_for(CLOSEST_METRES_PER_PIXEL, latitude);
        (self.widest_zoom().min(closest), closest)
    }

    /// Keeps the view on the map and within its zooms, then draws it.
    fn view_changed(&self) {
        let imp = self.imp();
        let (x, y) = imp.centre.get();
        imp.centre.set((x.clamp(0.0, 1.0), y.clamp(0.0, HEIGHT)));
        if self.width() > 0 {
            let (widest, closest) = self.zoom_limits();
            imp.zoom.set(imp.zoom.get().clamp(widest, closest));
        }
        self.queue_allocate();
        self.queue_draw();
        if let Some(changed) = imp.on_view_changed.borrow().as_ref() {
            changed();
        }
    }

    /// Zooms to `zoom`, the point of the map under `about` staying there.
    fn zoom_about(&self, zoom: f64, about: (f64, f64)) {
        let imp = self.imp();
        let held = self.view().to_map(about);
        imp.zoom.set(zoom);
        // The zoom's limits first, then the centre that keeps the point.
        self.view_changed();
        let scale = map::world_pixels(imp.zoom.get());
        let (middle_x, middle_y) = self.middle();
        imp.centre.set((
            held.0 - (about.0 - middle_x) / scale,
            held.1 - (about.1 - middle_y) / scale,
        ));
        self.view_changed();
    }

    /// Puts the marker at a point of the widget, by hand.
    fn move_marker(&self, pixels: (f64, f64)) {
        let imp = self.imp();
        let (x, y) = self.view().to_map(pixels);
        imp.marker
            .set(Some((x.clamp(0.0, 1.0), y.clamp(0.0, HEIGHT))));
        imp.pin.set_visible(true);
        self.queue_allocate();
        if let (Some(place), Some(moved)) = (self.marker(), imp.on_marker_moved.borrow().as_ref()) {
            moved(place);
        }
    }

    /// Whether a point of the widget is on the marker.
    fn on_marker(&self, (x, y): (f64, f64)) -> bool {
        self.marker_pixels().is_some_and(|(tip_x, tip_y)| {
            (x - tip_x).abs() <= 13.0 && y <= tip_y + 6.0 && y >= tip_y - 33.0
        })
    }

    fn lift(&self, lifted: bool) {
        self.imp().pin.imp().lifted.set(lifted);
        self.imp().pin.queue_draw();
    }

    fn add_controllers(&self) {
        let drag = gtk::GestureDrag::new();
        drag.connect_drag_begin(glib::clone!(
            #[weak(rename_to = map)]
            self,
            move |_, x, y| {
                map.grab_focus();
                map.stop_easing();
                let imp = map.imp();
                imp.pressed.set((x, y));
                let on_marker = map.marker_pixels().filter(|_| map.on_marker((x, y)));
                imp.drag.set(Some(match on_marker {
                    Some((tip_x, tip_y)) => {
                        map.lift(true);
                        Drag::Marker((tip_x - x, tip_y - y))
                    }
                    None => Drag::Pan(imp.centre.get()),
                }));
            }
        ));
        drag.connect_drag_update(glib::clone!(
            #[weak(rename_to = map)]
            self,
            move |_, dx, dy| {
                let imp = map.imp();
                match imp.drag.get() {
                    Some(Drag::Pan((x, y))) => {
                        let scale = map.view().scale;
                        imp.centre.set((x - dx / scale, y - dy / scale));
                        map.view_changed();
                    }
                    Some(Drag::Marker((tip_dx, tip_dy))) => {
                        let (x, y) = imp.pressed.get();
                        map.move_marker((x + dx + tip_dx, y + dy + tip_dy));
                    }
                    None => {}
                }
            }
        ));
        drag.connect_drag_end(glib::clone!(
            #[weak(rename_to = map)]
            self,
            move |_, dx, dy| {
                match map.imp().drag.take() {
                    // A click drops the marker there, or is told.
                    Some(Drag::Pan(_)) if dx.hypot(dy) < CLICK_REACH => {
                        let pressed = map.imp().pressed.get();
                        if map.imp().drops_marker.get() {
                            map.move_marker(pressed);
                        }
                        if let Some(clicked) = map.imp().on_clicked.borrow().as_ref() {
                            clicked(pressed);
                        }
                    }
                    Some(Drag::Marker(_)) => map.lift(false),
                    _ => {}
                }
            }
        ));
        self.add_controller(drag);

        let motion = gtk::EventControllerMotion::new();
        motion.connect_motion(glib::clone!(
            #[weak(rename_to = map)]
            self,
            move |_, x, y| map.imp().pointer.set(Some((x, y)))
        ));
        motion.connect_leave(glib::clone!(
            #[weak(rename_to = map)]
            self,
            move |_| map.imp().pointer.set(None)
        ));
        self.add_controller(motion);

        let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
        scroll.connect_scroll(glib::clone!(
            #[weak(rename_to = map)]
            self,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |scroll, _, dy| {
                let about = map.imp().pointer.get().unwrap_or_else(|| map.middle());
                if scroll.unit() == gdk::ScrollUnit::Wheel {
                    map.ease_zoom(-dy * WHEEL_ZOOM, about);
                } else {
                    map.stop_easing();
                    map.zoom_about(map.zoom() - dy / SCROLL_PER_ZOOM, about);
                }
                glib::Propagation::Stop
            }
        ));
        self.add_controller(scroll);

        let pinch = gtk::GestureZoom::new();
        pinch.connect_begin(glib::clone!(
            #[weak(rename_to = map)]
            self,
            move |_, _| {
                map.stop_easing();
                map.imp().pinch_from.set(map.zoom());
            }
        ));
        pinch.connect_scale_changed(glib::clone!(
            #[weak(rename_to = map)]
            self,
            move |pinch, scale| {
                let about = pinch.bounding_box_center().unwrap_or_else(|| map.middle());
                map.zoom_about(map.imp().pinch_from.get() + scale.log2(), about);
            }
        ));
        self.add_controller(pinch);

        let keys = gtk::EventControllerKey::new();
        keys.connect_key_pressed(glib::clone!(
            #[weak(rename_to = map)]
            self,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |_, key, _, modifiers| map.key_pressed(key, modifiers)
        ));
        self.add_controller(keys);

        let focus = gtk::EventControllerFocus::new();
        let show_focus = |focused: bool| {
            glib::clone!(
                #[weak(rename_to = map)]
                self,
                move |_: &gtk::EventControllerFocus| {
                    let pin = &map.imp().pin;
                    pin.imp().focused.set(focused);
                    pin.queue_draw();
                }
            )
        };
        focus.connect_enter(show_focus(true));
        focus.connect_leave(show_focus(false));
        self.add_controller(focus);
    }

    fn key_pressed(&self, key: gdk::Key, modifiers: gdk::ModifierType) -> glib::Propagation {
        let step = if modifiers.contains(gdk::ModifierType::SHIFT_MASK) {
            FINE_STEP
        } else {
            STEP
        };
        let (dx, dy) = match key {
            gdk::Key::Left | gdk::Key::KP_Left => (-step, 0.0),
            gdk::Key::Right | gdk::Key::KP_Right => (step, 0.0),
            gdk::Key::Up | gdk::Key::KP_Up => (0.0, -step),
            gdk::Key::Down | gdk::Key::KP_Down => (0.0, step),
            gdk::Key::plus | gdk::Key::equal | gdk::Key::KP_Add => {
                self.zoom_by(1.0);
                return glib::Propagation::Stop;
            }
            gdk::Key::minus | gdk::Key::KP_Subtract => {
                self.zoom_by(-1.0);
                return glib::Propagation::Stop;
            }
            gdk::Key::Return | gdk::Key::KP_Enter | gdk::Key::ISO_Enter => {
                if let Some(activated) = self.imp().on_activated.borrow().as_ref() {
                    activated();
                }
                return glib::Propagation::Stop;
            }
            _ => return glib::Propagation::Proceed,
        };
        // Without the marker to move, the arrows pan the map.
        if !self.imp().drops_marker.get() {
            self.pan_by(-dx * PAN_PER_STEP, -dy * PAN_PER_STEP);
            return glib::Propagation::Stop;
        }
        // Without a marker, the first arrow drops it in the middle.
        let (x, y) = match self.marker_pixels() {
            Some((x, y)) => (x + dx, y + dy),
            None => self.middle(),
        };
        self.move_marker((x, y));
        // Near an edge of what shows, the map follows.
        let [left, right, top, bottom] = self.imp().insets.get();
        let (width, height) = (f64::from(self.width()), f64::from(self.height()));
        let beyond = |at: f64, low: f64, high: f64| {
            if high - low < 2.0 * EDGE {
                0.0
            } else {
                (low + EDGE - at).max(0.0) - (at - (high - EDGE)).max(0.0)
            }
        };
        let (pan_x, pan_y) = (
            beyond(x, left, width - right),
            beyond(y, top, height - bottom),
        );
        if pan_x != 0.0 || pan_y != 0.0 {
            self.pan_by(pan_x, pan_y);
        }
        glib::Propagation::Stop
    }

    /// The theme's colours: the dark ones when the text is light.
    fn palette(&self) -> &'static Palette {
        let text = self.color();
        let light = 0.2126 * text.red() + 0.7152 * text.green() + 0.0722 * text.blue();
        if light > 0.5 { &DARK } else { &LIGHT }
    }

    /// A name, written in its lettering at the screen's scale, or as it
    /// was lately: `id` tells it from the others of its lettering.
    fn written(
        &self,
        (lettering, id): (Lettering, u32),
        text: &str,
        (palette, scale): (&'static Palette, f64),
    ) -> Option<Written> {
        let key = (lettering, id, std::ptr::eq(palette, &DARK), scale.to_bits());
        let frame = self.imp().frames.get();
        let mut written = self.imp().written.borrow_mut();
        if let Some(name) = written.get_mut(&key) {
            name.drawn = frame;
            return Some(name.clone());
        }
        let (size, weight, spacing) = lettering.font();
        let capitals = matches!(
            lettering,
            Lettering::Area(LabelKind::Country | LabelKind::Region)
        );
        let layout = if capitals {
            self.create_pango_layout(Some(&text.to_uppercase()))
        } else {
            self.create_pango_layout(Some(text))
        };
        let mut font = self.pango_context().font_description().unwrap_or_default();
        font.set_absolute_size(size * f64::from(pango::SCALE));
        font.set_weight(weight);
        if lettering == Lettering::Area(LabelKind::Water) {
            font.set_style(pango::Style::Italic);
        }
        layout.set_font_description(Some(&font));
        if spacing > 0.0 {
            let attributes = pango::AttrList::new();
            attributes.insert(pango::AttrInt::new_letter_spacing(
                (spacing * size * f64::from(pango::SCALE)) as i32,
            ));
            layout.set_attributes(Some(&attributes));
        }
        // Over a halo of the land's colour, but on the water.
        let (colour, halo) = match lettering {
            Lettering::Town(_) => (&palette.name, Some(&palette.halo)),
            Lettering::Area(LabelKind::Water) => (&palette.water_name, None),
            Lettering::Area(_) => (&palette.area, Some(&palette.halo)),
        };
        let snapshot = gtk::Snapshot::new();
        let at = |dx: f32, dy: f32, colour: &gdk::RGBA| {
            snapshot.save();
            snapshot.translate(&graphene::Point::new(dx, dy));
            snapshot.append_layout(&layout, colour);
            snapshot.restore();
        };
        if let Some(halo) = halo {
            for (dx, dy) in [(-1.0, 0.0), (1.0, 0.0), (0.0, -1.0), (0.0, 1.0)] {
                at(dx, dy, halo);
            }
        }
        at(0.0, 0.0, colour);
        let (width, height) = layout.pixel_size();
        let name = Written {
            picture: Picture::of(&snapshot.to_node()?, scale)?,
            size: (f64::from(width), f64::from(height)),
            drawn: frame,
        };
        if written.len() >= WRITTEN_KEPT {
            // Those of the views before go: the names of this frame stay.
            written.retain(|_, name| name.drawn == frame);
        }
        written.insert(key, name.clone());
        Some(name)
    }

    /// A town's dot, centred on the origin: a city's is a ring; a
    /// town's a dot with an edge of the land's colour.
    fn dot(&self, size: TownSize, (palette, scale): (&'static Palette, f64)) -> Option<Picture> {
        let key = (size, std::ptr::eq(palette, &DARK), scale.to_bits());
        let mut dots = self.imp().dots.borrow_mut();
        if let Some(dot) = dots.get(&key) {
            return Some(dot.clone());
        }
        let (radius, edge, inside, outside) = match size {
            TownSize::City => (3.6, 1.6, &palette.land, &palette.town),
            TownSize::Large => (3.1, 1.0, &palette.town, &palette.land),
            TownSize::Small => (2.4, 1.0, &palette.town, &palette.land),
        };
        let dot = gsk::RoundedRect::from_rect(
            graphene::Rect::new(-radius, -radius, 2.0 * radius, 2.0 * radius),
            radius,
        );
        let snapshot = gtk::Snapshot::new();
        snapshot.push_rounded_clip(&dot);
        snapshot.append_color(inside, dot.bounds());
        snapshot.pop();
        snapshot.append_border(&dot, &[edge; 4], &[*outside; 4]);
        let picture = Picture::of(&snapshot.to_node()?, scale)?;
        dots.insert(key, picture.clone());
        Some(picture)
    }

    /// Whether a point is in the widget, or within `reach` of it.
    fn shows(&self, (x, y): (f64, f64), reach: f64) -> bool {
        x >= -reach
            && y >= -reach
            && x <= f64::from(self.width()) + reach
            && y <= f64::from(self.height()) + reach
    }

    /// Writes the names of areas, then draws the towns' dots and writes
    /// their names, those that show at the zoom and in the widget.
    fn snapshot_names(
        &self,
        snapshot: &gtk::Snapshot,
        names: &Names,
        view: View,
        (palette, scale): (&'static Palette, f64),
    ) {
        let imp = self.imp();
        imp.frames.set(imp.frames.get() + 1);
        let level = level_at(self.zoom());
        for (index, area) in names.areas().iter().enumerate() {
            let (x, y) = view.to_pixels((area.x, area.y));
            if !area.shows_at(level) || !self.shows((x, y), 200.0) {
                continue;
            }
            let lettering = (Lettering::Area(area.kind), index as u32);
            if let Some(name) = self.written(lettering, &area.name, (palette, scale)) {
                let corner = (x - name.size.0 / 2.0, y - name.size.1 / 2.0);
                name.picture.snapshot(snapshot, corner, scale);
            }
        }
        // A town's name is on its right: one up to 200 pixels left of the
        // widget may show.
        let (left, top) = view.to_map((-200.0, -8.0));
        let (right, bottom) = view.to_map((
            f64::from(self.width()) + 8.0,
            f64::from(self.height()) + 8.0,
        ));
        let towns = || names.towns_within(level, [left, top, right, bottom]);
        // The dots first, under every name.
        for (_, town) in towns() {
            let (x, y) = view.to_pixels((town.x, town.y));
            if self.shows((x, y), 8.0)
                && let Some(dot) = self.dot(town.size, (palette, scale))
            {
                dot.snapshot(snapshot, (x, y), scale);
            }
        }
        for (number, town) in towns() {
            let (x, y) = view.to_pixels((town.x, town.y));
            if town.name_from > level || !self.shows((x, y), 200.0) {
                continue;
            }
            let lettering = (Lettering::Town(town.size), number);
            if let Some(name) = self.written(lettering, names.town_name(town), (palette, scale)) {
                let corner = (x + 6.0, y - name.size.1 / 2.0);
                name.picture.snapshot(snapshot, corner, scale);
            }
        }
    }
}

/// The map's `+` and `−` buttons, one over the other: a pane for the
/// frame the map is in.
pub fn zoom_buttons(map: &MapView) -> gtk::Box {
    let buttons = gtk::Box::new(gtk::Orientation::Vertical, 0);
    buttons.add_css_class("map-zoom");
    for (icon, name, zooms) in [
        ("list-add-symbolic", "Zoom In", 1.0),
        ("list-remove-symbolic", "Zoom Out", -1.0),
    ] {
        let button = gtk::Button::from_icon_name(icon);
        button.set_tooltip_text(Some(name));
        button.update_property(&[gtk::accessible::Property::Label(name)]);
        button.set_focus_on_click(false);
        button.connect_clicked(glib::clone!(
            #[weak]
            map,
            move |_| map.zoom_by(zooms)
        ));
        buttons.append(&button);
    }
    buttons
}

/// A round distance whose bar is at most 110 pixels long when a pixel
/// covers `metres_per_pixel`: what it says, and its length in pixels.
pub fn scale_for(metres_per_pixel: f64) -> (String, i32) {
    let most = 110.0 * metres_per_pixel;
    let magnitude = 10_f64.powf(most.log10().floor());
    let round = [5.0, 2.0, 1.0]
        .into_iter()
        .map(|digit| digit * magnitude)
        .find(|&distance| distance <= most)
        .unwrap_or(magnitude);
    let text = if round >= 1000.0 {
        format!("{} km", round / 1000.0)
    } else {
        format!("{round} m")
    };
    (text, (round / metres_per_pixel).round() as i32)
}

/// The map's scale: a distance over a bar that long on the map. A pane
/// for the frame the map is in; it follows the map's zoom.
pub fn scale_bar(map: &MapView) -> gtk::Label {
    let bar = gtk::Label::new(None);
    bar.add_css_class("map-scale");
    bar.set_can_target(false);
    let update = glib::clone!(
        #[weak]
        map,
        #[weak]
        bar,
        move || {
            let (text, length) = scale_for(map.metres_per_pixel());
            if bar.label() != text {
                bar.set_label(&text);
            }
            bar.set_size_request(length, -1);
        }
    );
    update();
    map.connect_view_changed(update);
    bar
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_scale_is_a_round_distance() {
        assert_eq!(scale_for(120.0), ("10 km".to_owned(), 83));
        assert_eq!(scale_for(60.0), ("5 km".to_owned(), 83));
        assert_eq!(scale_for(2200.0), ("200 km".to_owned(), 91));
        assert_eq!(scale_for(4.0), ("200 m".to_owned(), 50));
        assert_eq!(scale_for(40_000.0), ("2000 km".to_owned(), 50));
    }

    #[test]
    fn a_view_places_the_map_and_reads_back() {
        let view = View {
            scale: 1024.0,
            origin: (100.0, -50.0),
        };
        assert_eq!(view.to_pixels((0.5, 0.25)), (612.0, 206.0));
        assert_eq!(view.to_map((612.0, 206.0)), (0.5, 0.25));
    }
}
