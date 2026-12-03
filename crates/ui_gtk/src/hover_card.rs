// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The card that appears over a thumbnail after the pointer rests on it:
//! the capture date in large type, the time and how long ago, the
//! capture-mode badges, the camera and its exposure, the place, and the
//! picture's size. It is a frosted popover whose arrow points at the
//! thumbnail.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::Duration,
};

use gtk::{gdk, glib, prelude::*};

use crate::{
    format,
    glass::GlassPopover,
    source::{
        BadgeKind, CivilDateTime, ItemDetails, ItemId, LibrarySource, LocalDateTime, MediaKind,
        TimelineItem,
    },
};

/// How long the pointer rests on a thumbnail before its card appears.
const HOVER_DELAY: Duration = Duration::from_millis(350);

/// The card's width, as in the mockup.
const CARD_WIDTH: i32 = 270;

/// The radius of the card's corners: its contents' `border-radius` in
/// style.css.
const CARD_RADIUS: f32 = 14.0;

/// One value of the exposure row, over its caption.
struct ExposureCell {
    value: gtk::Label,
}

impl ExposureCell {
    fn new(row: &gtk::Box, caption: &str) -> Self {
        let cell = gtk::Box::new(gtk::Orientation::Vertical, 0);
        cell.add_css_class("exposure-cell");
        let value = gtk::Label::new(None);
        value.add_css_class("exposure-value");
        let caption = gtk::Label::new(Some(caption));
        caption.add_css_class("exposure-caption");
        cell.append(&value);
        cell.append(&caption);
        row.append(&cell);
        Self { value }
    }

    fn set(&self, value: Option<String>) {
        self.value.set_label(value.as_deref().unwrap_or("–"));
    }
}

/// A row of an icon and a line of text.
fn icon_row(icon: &str, label: &gtk::Label) -> gtk::Box {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 7);
    row.add_css_class("card-row");
    let image = gtk::Image::from_icon_name(icon);
    image.add_css_class("card-icon");
    label.set_xalign(0.0);
    label.set_ellipsize(gtk::pango::EllipsizeMode::End);
    row.append(&image);
    row.append(label);
    row
}

pub struct HoverCard {
    popover: GlassPopover,
    date: gtk::Label,
    time: gtk::Label,
    badges: gtk::FlowBox,
    camera_row: gtk::Box,
    camera: gtk::Label,
    exposure_row: gtk::Box,
    aperture: ExposureCell,
    shutter: ExposureCell,
    iso: ExposureCell,
    focal_length: ExposureCell,
    place_row: gtk::Box,
    place: gtk::Label,
    footer: gtk::Label,
    /// The item whose card is shown or about to be.
    pending: Cell<Option<ItemId>>,
    timer: RefCell<Option<glib::SourceId>>,
    request: RefCell<Option<glib::JoinHandle<()>>>,
}

impl HoverCard {
    /// A card that points at thumbnails of `parent`.
    pub fn new(parent: &impl IsA<gtk::Widget>) -> Rc<Self> {
        let date = gtk::Label::new(None);
        date.add_css_class("card-date");
        date.set_xalign(0.0);
        date.set_wrap(true);
        let time = gtk::Label::new(None);
        time.add_css_class("card-subtitle");
        time.set_xalign(0.0);

        let badges = gtk::FlowBox::new();
        badges.add_css_class("card-badges");
        badges.set_selection_mode(gtk::SelectionMode::None);
        badges.set_max_children_per_line(8);
        badges.set_column_spacing(4);
        badges.set_row_spacing(4);
        badges.set_can_target(false);

        let camera = gtk::Label::new(None);
        let camera_row = icon_row("camera-photo-symbolic", &camera);

        let exposure_row = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        exposure_row.set_homogeneous(true);
        exposure_row.add_css_class("card-exposure");
        let aperture = ExposureCell::new(&exposure_row, "aperture");
        let shutter = ExposureCell::new(&exposure_row, "shutter");
        let iso = ExposureCell::new(&exposure_row, "ISO");
        let focal_length = ExposureCell::new(&exposure_row, "mm eq.");

        let place = gtk::Label::new(None);
        let place_row = icon_row("mark-location-symbolic", &place);
        let footer = gtk::Label::new(None);
        let footer_row = icon_row("image-x-generic-symbolic", &footer);
        footer_row.add_css_class("card-footer");

        let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
        content.add_css_class("hover-card");
        content.set_size_request(CARD_WIDTH, -1);
        for child in [
            date.upcast_ref::<gtk::Widget>(),
            time.upcast_ref(),
            badges.upcast_ref(),
            camera_row.upcast_ref(),
            exposure_row.upcast_ref(),
            place_row.upcast_ref(),
            footer_row.upcast_ref(),
        ] {
            content.append(child);
        }

        let popover = GlassPopover::new(CARD_RADIUS);
        popover.add_css_class("hover-card-popover");
        popover.set_child(Some(&content));
        popover.set_autohide(false);
        popover.set_has_arrow(true);
        popover.set_position(gtk::PositionType::Bottom);
        popover.set_can_focus(false);
        popover.set_can_target(false);
        popover.set_parent(parent);

        Rc::new(Self {
            popover,
            date,
            time,
            badges,
            camera_row,
            camera,
            exposure_row,
            aperture,
            shutter,
            iso,
            focal_length,
            place_row,
            place,
            footer,
            pending: Cell::new(None),
            timer: RefCell::new(None),
            request: RefCell::new(None),
        })
    }

    /// Show the card of `item`, whose picture is at `target` in the
    /// parent, once the pointer has rested on it for the hover delay.
    pub fn schedule(
        self: &Rc<Self>,
        source: Rc<dyn LibrarySource>,
        item: TimelineItem,
        target: gdk::Rectangle,
    ) {
        self.dismiss();
        self.pending.set(Some(item.id));
        let card = Rc::downgrade(self);
        let timer = glib::timeout_add_local_once(HOVER_DELAY, move || {
            let Some(card) = card.upgrade() else {
                return;
            };
            card.timer.take();
            let details = source.details(item.id);
            let card_for_details = Rc::downgrade(&card);
            let request = glib::spawn_future_local(async move {
                let details = details.await;
                if let (Some(card), Some(details)) = (card_for_details.upgrade(), details)
                    && card.pending.get() == Some(item.id)
                {
                    card.show(&item, &details, target);
                }
            });
            card.request.replace(Some(request));
        });
        self.timer.replace(Some(timer));
    }

    /// Hide the card, and forget any card about to appear.
    pub fn dismiss(&self) {
        self.pending.set(None);
        if let Some(timer) = self.timer.take() {
            timer.remove();
        }
        if let Some(request) = self.request.take() {
            request.abort();
        }
        if self.popover.is_visible() {
            self.popover.popdown();
        }
    }

    /// Place the popover; the parent calls this from its size allocation,
    /// as GTK requires of a popover's parent.
    pub fn present(&self) {
        if self.popover.is_visible() {
            self.popover.present();
        }
    }

    pub fn unparent(&self) {
        self.dismiss();
        self.popover.unparent();
    }

    fn show(&self, item: &TimelineItem, details: &ItemDetails, target: gdk::Rectangle) {
        let captured = details.captured_at.civil();
        self.date.set_label(&format::long_date(captured));
        self.time.set_label(&format!(
            "{} · {}",
            format::time_of_day(captured),
            format::days_ago(details.captured_at.day_number(), today())
        ));

        self.badges.remove_all();
        let video = match item.kind {
            MediaKind::Video { duration } => Some(format!("Video {}", format::duration(duration))),
            MediaKind::Photo => None,
        };
        let badges = details
            .badges
            .iter()
            .map(|badge| (badge.label.as_str(), badge.kind == BadgeKind::Mode))
            .chain(video.as_deref().map(|label| (label, true)));
        for (label, accent) in badges {
            let pill = gtk::Label::new(Some(label));
            pill.add_css_class("pill");
            if accent {
                pill.add_css_class("accent");
            }
            self.badges.append(&pill);
        }
        self.badges.set_visible(self.badges.first_child().is_some());

        self.camera_row.set_visible(details.camera.is_some());
        self.camera
            .set_label(details.camera.as_deref().unwrap_or_default());
        self.aperture.set(details.f_number.map(format::f_number));
        self.shutter
            .set(details.exposure_time.map(format::exposure_time));
        self.iso.set(details.iso.map(|iso| iso.to_string()));
        self.focal_length
            .set(details.focal_length_35mm.map(|mm| mm.to_string()));
        self.exposure_row.set_visible(
            details.f_number.is_some()
                || details.exposure_time.is_some()
                || details.iso.is_some()
                || details.focal_length_35mm.is_some(),
        );
        self.place_row.set_visible(details.place.is_some());
        self.place
            .set_label(details.place.as_deref().unwrap_or_default());
        let footer: Vec<String> = details
            .pixel_size
            .map(|(width, height)| format::pixel_size(width, height))
            .into_iter()
            .chain([format::file_size(details.file_size), details.format.clone()])
            .collect();
        self.footer.set_label(&footer.join(" · "));

        if let Some(root) = self.popover.parent().and_then(|parent| parent.root()) {
            self.popover.set_backdrop(&root);
        }
        self.popover.set_pointing_to(Some(&target));
        self.popover.popup();
    }
}

/// Today's day number on the local clock, to say how long ago an item was
/// captured.
fn today() -> i64 {
    glib::DateTime::now_local().map_or(0, |now| {
        LocalDateTime::from_civil(CivilDateTime {
            year: now.year(),
            month: now.month() as u32,
            day: now.day_of_month() as u32,
            hour: 0,
            minute: 0,
            second: 0,
        })
        .day_number()
    })
}
