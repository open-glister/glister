// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! One thumbnail of the timeline. The timeline recycles tiles: as one
//! scrolls out of view it is bound to an item scrolling in.

use std::cell::{Cell, OnceCell, RefCell};

use gtk::{gdk, glib, graphene, gsk, prelude::*, subclass::prelude::*};

use crate::{
    format,
    layout::{Rect, TileStyle},
    source::{ItemId, MediaKind, TimelineItem},
};

/// The duration badge's distance from the picture's corner.
const BADGE_INSET: i32 = 4;

/// The share of the text colour that a tile without its thumbnail yet is
/// filled with.
const PLACEHOLDER_ALPHA: f32 = 0.08;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct Tile {
        pub(super) id: Cell<Option<ItemId>>,
        pub(super) aspect_ratio: Cell<f32>,
        pub(super) style: Cell<TileStyle>,
        pub(super) texture: RefCell<Option<gdk::Texture>>,
        /// The thumbnail size last asked for, in device pixels.
        pub(super) edge: Cell<u32>,
        /// The thumbnail request under way.
        pub(super) request: RefCell<Option<glib::JoinHandle<()>>>,
        pub(super) badge: OnceCell<gtk::Label>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Tile {
        const NAME: &'static str = "GlisterTile";
        type Type = super::Tile;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_css_name("tile");
        }
    }

    impl ObjectImpl for Tile {
        fn constructed(&self) {
            self.parent_constructed();
            let badge = gtk::Label::new(None);
            badge.add_css_class("duration-badge");
            badge.set_visible(false);
            badge.set_parent(&*self.obj());
            let _ = self.badge.set(badge);
        }

        fn dispose(&self) {
            self.obj().cancel_request();
            if let Some(badge) = self.badge.get() {
                badge.unparent();
            }
        }
    }

    impl WidgetImpl for Tile {
        fn size_allocate(&self, width: i32, height: i32, _baseline: i32) {
            let Some(badge) = self.badge.get().filter(|badge| badge.is_visible()) else {
                return;
            };
            // The badge sits in the picture's corner, inside the tile.
            let picture = match self.style.get() {
                TileStyle::Whole => self.obj().picture_rect(width as f32, height as f32),
                TileStyle::Square | TileStyle::Mosaic => Rect {
                    x: 0.0,
                    y: 0.0,
                    width: width as f32,
                    height: height as f32,
                },
            };
            let (_, natural) = badge.preferred_size();
            let x = picture.x.round() as i32 + BADGE_INSET;
            let y = (picture.y + picture.height).round() as i32 - BADGE_INSET - natural.height();
            badge.allocate(
                natural.width(),
                natural.height(),
                -1,
                Some(gsk::Transform::new().translate(&graphene::Point::new(x as f32, y as f32))),
            );
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let tile = self.obj();
            let (width, height) = (tile.width() as f32, tile.height() as f32);
            let picture = tile.picture_rect(width, height);
            let picture = graphene::Rect::new(picture.x, picture.y, picture.width, picture.height);
            match self.texture.borrow().as_ref() {
                Some(texture) => {
                    let bounds = graphene::Rect::new(0.0, 0.0, width, height);
                    let cover = self.style.get() == TileStyle::Square;
                    if cover {
                        snapshot.push_clip(&bounds);
                    }
                    snapshot.append_scaled_texture(texture, gsk::ScalingFilter::Linear, &picture);
                    if cover {
                        snapshot.pop();
                    }
                }
                None => {
                    let mut color = tile.color();
                    color.set_alpha(PLACEHOLDER_ALPHA);
                    snapshot.append_color(&color, &picture);
                }
            }
            if let Some(badge) = self.badge.get() {
                tile.snapshot_child(badge, snapshot);
            }
        }
    }
}

glib::wrapper! {
    pub struct Tile(ObjectSubclass<imp::Tile>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Default for Tile {
    fn default() -> Self {
        glib::Object::new()
    }
}

impl Tile {
    /// Show `item` in `style`, without a thumbnail until one is set.
    pub fn bind(&self, item: &TimelineItem, style: TileStyle) {
        let imp = self.imp();
        self.cancel_request();
        imp.id.set(Some(item.id));
        imp.aspect_ratio.set(item.aspect_ratio);
        imp.style.set(style);
        imp.texture.replace(None);
        imp.edge.set(0);
        if let Some(badge) = imp.badge.get() {
            match item.kind {
                MediaKind::Video { duration } => {
                    badge.set_label(&format!("▶ {}", format::duration(duration)));
                    badge.set_visible(true);
                }
                MediaKind::Photo => badge.set_visible(false),
            }
        }
        self.queue_draw();
    }

    pub fn id(&self) -> Option<ItemId> {
        self.imp().id.get()
    }

    pub fn set_style(&self, style: TileStyle) {
        if self.imp().style.replace(style) != style {
            self.queue_allocate();
            self.queue_draw();
        }
    }

    pub fn set_texture(&self, texture: Option<gdk::Texture>) {
        self.imp().texture.replace(texture);
        self.queue_draw();
    }

    pub fn has_texture(&self) -> bool {
        self.imp().texture.borrow().is_some()
    }

    /// The thumbnail size last asked for.
    pub fn edge(&self) -> u32 {
        self.imp().edge.get()
    }

    /// Show `texture`, a thumbnail `edge` device pixels large.
    pub fn show_thumbnail(&self, edge: u32, texture: gdk::Texture) {
        self.cancel_request();
        self.imp().edge.set(edge);
        self.set_texture(Some(texture));
    }

    /// Keep `request`, which fetches a thumbnail `edge` device pixels
    /// large, cancelling the one under way.
    pub fn set_request(&self, edge: u32, request: glib::JoinHandle<()>) {
        self.cancel_request();
        self.imp().edge.set(edge);
        self.imp().request.replace(Some(request));
    }

    /// Stop fetching the thumbnail: the tile no longer needs it.
    pub fn cancel_request(&self) {
        if let Some(request) = self.imp().request.take() {
            request.abort();
        }
    }

    /// Where the picture goes in a tile `width` by `height`: the whole
    /// tile, except in the Whole style, where it keeps its aspect ratio.
    fn picture_rect(&self, width: f32, height: f32) -> Rect {
        let bounds = Rect {
            x: 0.0,
            y: 0.0,
            width,
            height,
        };
        let aspect_ratio = self.imp().aspect_ratio.get().max(0.01);
        match self.imp().style.get() {
            TileStyle::Whole => bounds.contain(aspect_ratio),
            TileStyle::Mosaic => bounds,
            // Fill the square: the larger of the two scales, centred and
            // clipped by the tile.
            TileStyle::Square => {
                let (cover_width, cover_height) = if aspect_ratio >= width / height.max(1.0) {
                    (height * aspect_ratio, height)
                } else {
                    (width, width / aspect_ratio)
                };
                Rect {
                    x: (width - cover_width) / 2.0,
                    y: (height - cover_height) / 2.0,
                    width: cover_width,
                    height: cover_height,
                }
            }
        }
    }
}
