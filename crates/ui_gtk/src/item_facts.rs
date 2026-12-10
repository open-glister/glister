// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The facts about one item, as the hover card and the viewer's inspector
//! show them: the capture date in large type, the time and how long ago,
//! the capture-mode badges, the camera and its exposure, the place (its
//! name over its coordinates, and a dot on a map of the world or of the
//! land around it), the tags and the picture's size. Both show the same.

use gtk::prelude::*;

use crate::{
    days, format,
    source::{BadgeKind, ItemDetails, MediaKind, PlaceMap, TimelineItem},
    world_map::WorldMap,
};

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

pub struct ItemFacts {
    pub widget: gtk::Box,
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
    map: WorldMap,
    tags_row: gtk::Box,
    tags: gtk::Label,
    footer: gtk::Label,
}

impl ItemFacts {
    pub fn new() -> Self {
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
        let map = WorldMap::default();
        map.set_visible(false);
        let tags = gtk::Label::new(None);
        let tags_row = icon_row("user-bookmarks-symbolic", &tags);
        // Every tag shows, on as many lines as they need.
        tags.set_ellipsize(gtk::pango::EllipsizeMode::None);
        tags.set_wrap(true);
        // Many tags make more lines, not a wider card.
        tags.set_max_width_chars(40);
        tags_row.set_visible(false);
        let footer = gtk::Label::new(None);
        let footer_row = icon_row("image-x-generic-symbolic", &footer);
        footer_row.add_css_class("card-footer");

        let widget = gtk::Box::new(gtk::Orientation::Vertical, 0);
        for child in [
            date.upcast_ref::<gtk::Widget>(),
            time.upcast_ref(),
            badges.upcast_ref(),
            camera_row.upcast_ref(),
            exposure_row.upcast_ref(),
            place_row.upcast_ref(),
            map.upcast_ref(),
            tags_row.upcast_ref(),
            footer_row.upcast_ref(),
        ] {
            widget.append(child);
        }
        Self {
            widget,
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
            map,
            tags_row,
            tags,
            footer,
        }
    }

    /// How much of the world the map of the place shows.
    pub fn set_place_map(&self, shown: PlaceMap) {
        self.map.set_shown(shown);
    }

    /// Shows the facts of `item`.
    pub fn show(&self, item: &TimelineItem, details: &ItemDetails) {
        let captured = details.captured_at.civil();
        self.date.set_label(&format::long_date(captured));
        self.time.set_label(&format!(
            "{} · {}",
            format::time_of_day(captured),
            format::days_ago(details.captured_at.day_number(), days::today().day_number(),)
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
        // One line each: an ellipsized label ellipsizes each line apart.
        let place: Vec<String> = details
            .place_name
            .clone()
            .into_iter()
            .chain(details.position.map(format::coordinates))
            .collect();
        self.place_row.set_visible(!place.is_empty());
        self.place.set_label(&place.join("\n"));
        self.map.set_visible(details.position.is_some());
        self.map.set_position(details.position);
        self.tags_row.set_visible(!details.tags.is_empty());
        self.tags.set_label(&details.tags.join(", "));
        let footer: Vec<String> = details
            .pixel_size
            .map(|(width, height)| format::pixel_size(width, height))
            .into_iter()
            .chain([format::file_size(details.file_size), details.format.clone()])
            .collect();
        self.footer.set_label(&footer.join(" · "));
    }
}
