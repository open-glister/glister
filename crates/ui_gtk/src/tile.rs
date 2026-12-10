// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! One thumbnail of the timeline. The timeline recycles tiles: as one
//! scrolls out of view it is bound to an item scrolling in.
//!
//! A video playing while the pointer rests on it ([`crate::hover_preview`])
//! is drawn in place of the thumbnail, in the same place.
//!
//! Over the picture: a video's duration, the check of a selected or
//! imported item, a favourite's heart and, only when the main menu's
//! options ask for them ([`Tile::set_labels`]), the picture's place and its
//! tags, each an icon and its text, stacked from the bottom right corner,
//! beside the heart. A grid that never showed them holds no widget for
//! them.

use std::cell::{Cell, OnceCell, RefCell};

use gtk::{gdk, glib, graphene, gsk, prelude::*, subclass::prelude::*};

use crate::{
    format,
    layout::{Rect, TileStyle},
    source::{ItemId, MediaKind, TimelineItem},
};

/// The duration badge's and the heart's distance from the picture's
/// corners.
const BADGE_INSET: i32 = 4;

/// The check badge's distance from the picture's corner, clear of the
/// selection outline.
const CHECK_INSET: i32 = 7;

/// The space between two chips, and between a chip and the duration under
/// it.
const CHIP_GAP: i32 = 2;

/// The narrowest picture that shows chips. Narrower, a chip holds three
/// letters and hides much of the picture: thumbnails of the smallest
/// size, 72 pixels, show none (laid out, they stay under 80 pixels in a
/// grid of ten columns or more), nor do the narrow upright pictures of a
/// mosaic of small thumbnails.
pub const LABELS_MIN_WIDTH: f32 = 80.0;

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
        /// The thumbnail size the tile wants, in device pixels.
        pub(super) edge: Cell<u32>,
        /// Whether the texture shown is that size.
        pub(super) ready: Cell<bool>,
        pub(super) badge: OnceCell<gtk::Label>,
        /// The check in the picture's corner while it is selected or
        /// imported.
        pub(super) check: OnceCell<gtk::Image>,
        pub(super) selected: Cell<bool>,
        pub(super) imported: Cell<bool>,
        /// The heart in the picture's corner while it is a favourite.
        pub(super) heart: OnceCell<gtk::Image>,
        /// The icon in the middle while the original is missing.
        pub(super) missing: OnceCell<gtk::Image>,
        /// The chips naming the picture's place and its tags, each an
        /// icon before its text, made when first shown.
        pub(super) place: OnceCell<gtk::Box>,
        pub(super) tags: OnceCell<gtk::Box>,
        /// The video drawn in place of the thumbnail, and the handler that
        /// redraws the tile at each of its frames.
        pub(super) video: RefCell<Option<(gdk::Paintable, glib::SignalHandlerId)>>,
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
            let check = gtk::Image::from_icon_name("object-select-symbolic");
            check.add_css_class("check-badge");
            check.set_visible(false);
            check.set_parent(&*self.obj());
            let _ = self.check.set(check);
            let heart = gtk::Image::from_icon_name("glister-heart-filled-symbolic");
            heart.add_css_class("favourite-badge");
            heart.set_visible(false);
            heart.set_parent(&*self.obj());
            let _ = self.heart.set(heart);
            let missing = gtk::Image::from_icon_name("image-missing-symbolic");
            missing.add_css_class("missing-badge");
            missing.set_visible(false);
            missing.set_parent(&*self.obj());
            let _ = self.missing.set(missing);
        }

        fn dispose(&self) {
            self.obj().set_video(None);
            if let Some(badge) = self.badge.get() {
                badge.unparent();
            }
            if let Some(check) = self.check.get() {
                check.unparent();
            }
            if let Some(heart) = self.heart.get() {
                heart.unparent();
            }
            if let Some(missing) = self.missing.get() {
                missing.unparent();
            }
            for chip in [self.place.get(), self.tags.get()].into_iter().flatten() {
                chip.unparent();
            }
        }
    }

    impl WidgetImpl for Tile {
        fn size_allocate(&self, width: i32, height: i32, _baseline: i32) {
            // The badges sit in the picture's corners, inside the tile.
            let picture = match self.style.get() {
                TileStyle::Whole => self.obj().picture_rect(width as f32, height as f32),
                TileStyle::Square | TileStyle::Mosaic => Rect {
                    x: 0.0,
                    y: 0.0,
                    width: width as f32,
                    height: height as f32,
                },
            };
            if let Some(badge) = self.badge.get().filter(|badge| badge.is_visible()) {
                let (_, natural) = badge.preferred_size();
                let x = picture.x.round() as i32 + BADGE_INSET;
                let y =
                    (picture.y + picture.height).round() as i32 - BADGE_INSET - natural.height();
                allocate_at(badge, x, y, natural.width(), natural.height());
            }
            if let Some(check) = self.check.get().filter(|check| check.is_visible()) {
                let (_, natural) = check.preferred_size();
                let x = picture.x.round() as i32 + CHECK_INSET;
                let y = picture.y.round() as i32 + CHECK_INSET;
                allocate_at(check, x, y, natural.width(), natural.height());
            }
            if let Some(heart) = self.heart.get().filter(|heart| heart.is_visible()) {
                let (_, natural) = heart.preferred_size();
                let x = (picture.x + picture.width).round() as i32 - BADGE_INSET - natural.width();
                let y =
                    (picture.y + picture.height).round() as i32 - BADGE_INSET - natural.height();
                allocate_at(heart, x, y, natural.width(), natural.height());
            }
            self.allocate_chips(&picture);
            // In the middle of the tile, which shows it whatever the style.
            if let Some(missing) = self.missing.get().filter(|missing| missing.is_visible()) {
                let (_, natural) = missing.preferred_size();
                let x = (width - natural.width()) / 2;
                let y = (height - natural.height()) / 2;
                allocate_at(missing, x, y, natural.width(), natural.height());
            }
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let tile = self.obj();
            let (width, height) = (tile.width() as f32, tile.height() as f32);
            let picture = tile.picture_rect(width, height);
            let picture = graphene::Rect::new(picture.x, picture.y, picture.width, picture.height);
            // A square cell crops its picture, placeholder included.
            let cover = self.style.get() == TileStyle::Square;
            if cover {
                snapshot.push_clip(&graphene::Rect::new(0.0, 0.0, width, height));
            }
            let video = self.video.borrow();
            match (video.as_ref(), self.texture.borrow().as_ref()) {
                (Some((video, _)), _) => {
                    snapshot.save();
                    snapshot.translate(&graphene::Point::new(picture.x(), picture.y()));
                    video.snapshot(
                        snapshot,
                        f64::from(picture.width()),
                        f64::from(picture.height()),
                    );
                    snapshot.restore();
                }
                // A plain texture node, which GTK's GPU renderer filters
                // linearly. It would draw a scaled-texture node through an
                // offscreen of its own, every frame, at any scale but 1
                // (HiDPI) and in the header's mirrored backdrop.
                (None, Some(texture)) => snapshot.append_texture(texture, &picture),
                (None, None) => {
                    let mut color = tile.color();
                    color.set_alpha(PLACEHOLDER_ALPHA);
                    snapshot.append_color(&color, &picture);
                }
            }
            if cover {
                snapshot.pop();
            }
            if let Some(badge) = self.badge.get() {
                tile.snapshot_child(badge, snapshot);
            }
            if let Some(check) = self.check.get() {
                tile.snapshot_child(check, snapshot);
            }
            if let Some(heart) = self.heart.get() {
                tile.snapshot_child(heart, snapshot);
            }
            if let Some(missing) = self.missing.get() {
                tile.snapshot_child(missing, snapshot);
            }
            for chip in [self.place.get(), self.tags.get()].into_iter().flatten() {
                tile.snapshot_child(chip, snapshot);
            }
        }
    }

    impl Tile {
        /// Places the chips shown over `picture`, from its bottom right
        /// corner up: the tags, then the place. The first ends beside the
        /// heart when there is one; a video's duration stays under them.
        /// None on a picture too narrow or too low.
        fn allocate_chips(&self, picture: &Rect) {
            let chips = [self.tags.get(), self.place.get()];
            let mut chips = chips
                .into_iter()
                .flatten()
                .filter(|chip| chip.is_visible())
                .peekable();
            if chips.peek().is_none() {
                return;
            }
            let duration = self.badge.get().filter(|badge| badge.is_visible());
            let heart = self.heart.get().filter(|heart| heart.is_visible());
            let left = picture.x.round() as i32 + BADGE_INSET;
            let room = picture.width.round() as i32 - 2 * BADGE_INSET;
            let top = picture.y.round() as i32 + BADGE_INSET;
            let mut bottom = (picture.y + picture.height).round() as i32 - BADGE_INSET;
            // The room the heart takes on the row it shares with a chip.
            let mut beside = 0;
            match (duration, heart) {
                (Some(duration), _) => bottom -= duration.preferred_size().1.height() + CHIP_GAP,
                (None, Some(heart)) => beside = heart.preferred_size().1.width() + BADGE_INSET,
                (None, None) => {}
            }
            for chip in chips {
                let (minimum, natural) = chip.preferred_size();
                let width = natural.width().min(room - beside);
                let fits = picture.width >= LABELS_MIN_WIDTH
                    && width >= minimum.width()
                    && bottom - natural.height() >= top;
                chip.set_child_visible(fits);
                if fits {
                    let y = bottom - natural.height();
                    let x = left + room - beside - width;
                    allocate_at(chip, x, y, width, natural.height());
                    bottom = y - CHIP_GAP;
                    beside = 0;
                }
            }
        }
    }

    /// Places `widget` at (`x`, `y`) in its tile.
    fn allocate_at(widget: &impl IsA<gtk::Widget>, x: i32, y: i32, width: i32, height: i32) {
        widget.allocate(
            width,
            height,
            -1,
            Some(gsk::Transform::new().translate(&graphene::Point::new(x as f32, y as f32))),
        );
    }
}

/// The text of a chip, after its icon.
fn chip_name(chip: &gtk::Box) -> Option<gtk::Label> {
    chip.last_child().and_downcast()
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
        imp.id.set(Some(item.id));
        imp.aspect_ratio.set(item.aspect_ratio);
        imp.style.set(style);
        imp.texture.replace(None);
        imp.edge.set(0);
        imp.ready.set(false);
        self.set_video(None);
        if let Some(badge) = imp.badge.get() {
            match item.kind {
                // A video not read yet, as a device's, has no duration.
                MediaKind::Video { duration } if duration.is_zero() => {
                    badge.set_label("▶");
                    badge.set_visible(true);
                }
                MediaKind::Video { duration } => {
                    badge.set_label(&format!("▶ {}", format::duration(duration)));
                    badge.set_visible(true);
                }
                MediaKind::Photo => badge.set_visible(false),
            }
        }
        self.set_favourite(item.favourite);
        self.set_missing(false);
        self.set_labels(None, None);
        self.queue_draw();
    }

    /// Shows the picture's place and its tags over it, each as a chip, or
    /// not: `None` for none.
    pub fn set_labels(&self, place: Option<&str>, tags: Option<&str>) {
        let imp = self.imp();
        // The icons the info card gives a place and tags.
        for (chip, icon, text) in [
            (&imp.place, "mark-location-symbolic", place),
            (&imp.tags, "user-bookmarks-symbolic", tags),
        ] {
            let chip = match (chip.get(), text) {
                (Some(chip), _) => chip,
                (None, None) => continue,
                // Made when first shown.
                (None, Some(_)) => chip.get_or_init(|| {
                    let chip = gtk::Box::new(gtk::Orientation::Horizontal, 3);
                    chip.add_css_class("grid-chip");
                    chip.append(&gtk::Image::from_icon_name(icon));
                    let name = gtk::Label::new(None);
                    name.set_ellipsize(gtk::pango::EllipsizeMode::End);
                    chip.append(&name);
                    chip.set_visible(false);
                    chip.set_parent(self);
                    chip
                }),
            };
            if let (Some(text), Some(name)) = (text, chip_name(chip))
                && name.label() != text
            {
                name.set_label(text);
                self.queue_allocate();
            }
            if chip.is_visible() != text.is_some() {
                chip.set_visible(text.is_some());
                self.queue_allocate();
            }
        }
    }

    /// The place and the tags shown over the picture, if they are and
    /// they fit.
    pub fn labels(&self) -> (Option<String>, Option<String>) {
        let shown = |chip: &OnceCell<gtk::Box>| {
            chip.get()
                .filter(|chip| chip.is_visible() && chip.is_child_visible())
                .and_then(chip_name)
                .map(|name| name.label().to_string())
        };
        (shown(&self.imp().place), shown(&self.imp().tags))
    }

    /// Shows a heart in the picture's corner while it is a favourite.
    pub fn set_favourite(&self, favourite: bool) {
        if let Some(heart) = self.imp().heart.get()
            && heart.is_visible() != favourite
        {
            heart.set_visible(favourite);
            self.queue_allocate();
        }
    }

    pub fn is_favourite(&self) -> bool {
        self.imp().heart.get().is_some_and(gtk::Image::is_visible)
    }

    /// Shows that the item's original is missing, an icon in the middle
    /// and a tooltip that says so, or not.
    pub fn set_missing(&self, missing: bool) {
        if let Some(icon) = self.imp().missing.get()
            && icon.is_visible() != missing
        {
            icon.set_visible(missing);
            self.set_tooltip_text(missing.then_some("Original file not found"));
            self.queue_allocate();
        }
    }

    pub fn is_missing(&self) -> bool {
        self.imp().missing.get().is_some_and(gtk::Image::is_visible)
    }

    pub fn id(&self) -> Option<ItemId> {
        self.imp().id.get()
    }

    /// Shows the tile selected, outlined in the accent colour with a check
    /// in its corner (style.css), or not.
    pub fn set_selected(&self, selected: bool) {
        let imp = self.imp();
        if imp.selected.replace(selected) == selected {
            return;
        }
        if selected {
            self.add_css_class("selected");
        } else {
            self.remove_css_class("selected");
        }
        self.show_check();
    }

    /// Shows the file imported, outlined in green with a green check
    /// (style.css), over its selection, or not.
    pub fn set_imported(&self, imported: bool) {
        let imp = self.imp();
        if imp.imported.replace(imported) == imported {
            return;
        }
        if imported {
            self.add_css_class("imported");
        } else {
            self.remove_css_class("imported");
        }
        self.show_check();
    }

    fn show_check(&self) {
        let imp = self.imp();
        if let Some(check) = imp.check.get() {
            check.set_visible(imp.selected.get() || imp.imported.get());
        }
    }

    pub fn is_selected(&self) -> bool {
        self.imp().selected.get()
    }

    pub fn set_style(&self, style: TileStyle) {
        if self.imp().style.replace(style) != style {
            self.queue_allocate();
            self.queue_draw();
        }
    }

    /// Draws `video`'s frames in place of the thumbnail; `None` goes back
    /// to the thumbnail.
    pub fn set_video(&self, video: Option<&gdk::Paintable>) {
        let imp = self.imp();
        if let Some((old, handler)) = imp.video.take() {
            old.disconnect(handler);
        } else if video.is_none() {
            return;
        }
        if let Some(video) = video {
            let tile = self.downgrade();
            let handler = video.connect_invalidate_contents(move |_| {
                if let Some(tile) = tile.upgrade() {
                    tile.queue_draw();
                }
            });
            imp.video.replace(Some((video.clone(), handler)));
        }
        self.queue_draw();
    }

    /// Whether a video is drawn in place of the thumbnail.
    pub fn has_video(&self) -> bool {
        self.imp().video.borrow().is_some()
    }

    /// The thumbnail shown, if any.
    pub fn texture(&self) -> Option<gdk::Texture> {
        self.imp().texture.borrow().clone()
    }

    /// The thumbnail size the tile wants.
    pub fn edge(&self) -> u32 {
        self.imp().edge.get()
    }

    /// Whether the tile shows its thumbnail at the size it wants, or knows
    /// there is none.
    pub fn is_ready(&self) -> bool {
        self.imp().ready.get()
    }

    /// Want a thumbnail `edge` device pixels large, showing the current one
    /// meanwhile.
    pub fn want(&self, edge: u32) {
        self.imp().edge.set(edge);
        self.imp().ready.set(false);
    }

    /// Show `texture`, the thumbnail the tile wants; `None` when there is
    /// none to show.
    pub fn show_thumbnail(&self, texture: Option<gdk::Texture>) {
        let imp = self.imp();
        imp.ready.set(true);
        if texture.is_some() {
            imp.texture.replace(texture);
            self.queue_draw();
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
            // clipped by the tile. By the thumbnail's own shape once shown:
            // a file not in the library yet, as a phone's, comes without
            // its item's.
            TileStyle::Square => {
                let aspect_ratio = self
                    .imp()
                    .texture
                    .borrow()
                    .as_ref()
                    .map_or(aspect_ratio, |texture| {
                        texture.width() as f32 / texture.height().max(1) as f32
                    });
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
