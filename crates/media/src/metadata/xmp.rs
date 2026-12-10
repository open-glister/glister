// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! XMP packet reading: simple properties (in attribute or element form) and
//! the GContainer directory, matched by namespace URI.

use glister_edits::{Adjustments, CropBox, Edits, RedEye};

use super::{CaptureTime, Orientation};

const NS_RDF: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";
const NS_X: &str = "adobe:ns:meta/";
pub(crate) const NS_XMP: &str = "http://ns.adobe.com/xap/1.0/";
pub(crate) const NS_EXIF: &str = "http://ns.adobe.com/exif/1.0/";
pub(crate) const NS_TIFF: &str = "http://ns.adobe.com/tiff/1.0/";
pub(crate) const NS_PHOTOSHOP: &str = "http://ns.adobe.com/photoshop/1.0/";
pub(crate) const NS_DC: &str = "http://purl.org/dc/elements/1.1/";
pub(crate) const NS_LIGHTROOM: &str = "http://ns.adobe.com/lightroom/1.0/";
/// Glister's namespace, where it writes a photo's edits. Version 1.0
/// held Shotwell's units (before #115): its values are not read.
const NS_GLISTER: &str = "https://open-glister.github.io/glister/ns/edits/2.0/";
const NS_XML: &str = "http://www.w3.org/XML/1998/namespace";
/// Adobe gain map namespace used by Ultra HDR.
pub(crate) const NS_HDRGM: &str = "http://ns.adobe.com/hdr-gain-map/1.0/";
pub(crate) const NS_GCAMERA: &str = "http://ns.google.com/photos/1.0/camera/";
pub(crate) const NS_GPANO: &str = "http://ns.google.com/photos/1.0/panorama/";
pub(crate) const NS_CONTAINER: &str = "http://ns.google.com/photos/1.0/container/";
pub(crate) const NS_ITEM: &str = "http://ns.google.com/photos/1.0/container/item/";

/// What every Google Camera `GCamera:SpecialTypeID` value starts with.
pub(crate) const SPECIAL_TYPE_PREFIX: &str =
    "com.google.android.apps.camera.gallery.specialtype.SpecialType-";

/// XMP packets are small; anything larger is not parsed.
pub(crate) const MAX_PACKET_BYTES: usize = 4 * 1024 * 1024;
const MAX_NODES: u32 = 100_000;

/// One `Container:Item` of a GContainer directory, in directory order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ContainerItem {
    pub(crate) semantic: String,
    pub(crate) mime: String,
    pub(crate) length: u64,
    pub(crate) padding: u64,
}

#[derive(Debug, Default)]
pub(crate) struct Xmp {
    /// `(namespace URI, local name, value)` of every simple property.
    properties: Vec<(String, String, String)>,
    /// `(namespace URI, local name, value)` of every text item of an
    /// array property (`rdf:Bag`, `rdf:Seq` or `rdf:Alt`).
    array_items: Vec<(String, String, String)>,
    items: Vec<ContainerItem>,
    /// `dc:title`, a language alternative.
    title: Option<String>,
    /// `dc:description`, a language alternative.
    description: Option<String>,
}

impl Xmp {
    pub(crate) fn parse(packet: &[u8]) -> Option<Self> {
        if packet.len() > MAX_PACKET_BYTES {
            return None;
        }
        let text = std::str::from_utf8(packet).ok()?;
        let text = text.trim_end_matches(|c: char| c == '\0' || c.is_whitespace());
        let options = roxmltree::ParsingOptions {
            allow_dtd: false,
            nodes_limit: MAX_NODES,
            ..roxmltree::ParsingOptions::default()
        };
        let document = roxmltree::Document::parse_with_options(text, options).ok()?;

        let mut xmp = Xmp::default();
        for node in document.descendants().filter(roxmltree::Node::is_element) {
            for attribute in node.attributes() {
                if let Some(namespace) = attribute.namespace()
                    && namespace != NS_RDF
                    && namespace != NS_X
                {
                    xmp.properties.push((
                        namespace.to_owned(),
                        attribute.name().to_owned(),
                        attribute.value().to_owned(),
                    ));
                }
            }
            let name = node.tag_name();
            if let Some(namespace) = name.namespace()
                && namespace != NS_RDF
                && !node.children().any(|child| child.is_element())
                && let Some(text) = node.text()
                && !text.trim().is_empty()
            {
                xmp.properties.push((
                    namespace.to_owned(),
                    name.name().to_owned(),
                    text.trim().to_owned(),
                ));
            }
            if name.namespace() == Some(NS_RDF)
                && name.name() == "li"
                && !node.children().any(|child| child.is_element())
                && let Some(text) = node.text()
                && !text.trim().is_empty()
                && let Some(property) = node
                    .parent_element()
                    .and_then(|array| array.parent_element())
                && let Some(namespace) = property.tag_name().namespace()
                && namespace != NS_RDF
            {
                xmp.array_items.push((
                    namespace.to_owned(),
                    property.tag_name().name().to_owned(),
                    text.trim().to_owned(),
                ));
            }
            if name.namespace() == Some(NS_CONTAINER) && name.name() == "Item" {
                xmp.items.push(container_item(node));
            }
            if name.namespace() == Some(NS_DC) && name.name() == "title" && xmp.title.is_none() {
                xmp.title = language_alternative(node);
            }
            if name.namespace() == Some(NS_DC)
                && name.name() == "description"
                && xmp.description.is_none()
            {
                xmp.description = language_alternative(node);
            }
        }
        Some(xmp)
    }

    fn property(&self, namespace: &str, name: &str) -> Option<&str> {
        self.properties
            .iter()
            .find(|(ns, local, _)| ns == namespace && local == name)
            .map(|(_, _, value)| value.as_str())
    }

    /// Every value of a property: its simple value, or its array's items.
    fn values<'a>(&'a self, namespace: &'a str, name: &'a str) -> impl Iterator<Item = &'a str> {
        self.properties
            .iter()
            .chain(&self.array_items)
            .filter(move |(ns, local, _)| ns == namespace && local == name)
            .map(|(_, _, value)| value.as_str())
    }

    pub(crate) fn container_items(&self) -> &[ContainerItem] {
        &self.items
    }

    /// Ultra HDR primary images declare the gain map version.
    pub(crate) fn declares_gain_map(&self) -> bool {
        self.property(NS_HDRGM, "Version").is_some()
    }

    pub(crate) fn declares_motion_photo(&self) -> bool {
        self.property(NS_GCAMERA, "MotionPhoto") == Some("1")
    }

    /// Legacy Motion Photo (`MicroVideo`): the video is the last N bytes.
    pub(crate) fn micro_video_offset(&self) -> Option<u64> {
        if self.property(NS_GCAMERA, "MicroVideo") != Some("1") {
            return None;
        }
        self.property(NS_GCAMERA, "MicroVideoOffset")?
            .parse()
            .ok()
            .filter(|&offset| offset > 0)
    }

    /// Google Camera's `GCamera:SpecialTypeID` names the mode a photo was
    /// taken in, read by Google Photos for its badges. ExifTool lists it as
    /// a list (an `rdf:Bag`); `special_type` is the part after
    /// [`SPECIAL_TYPE_PREFIX`], such as `NIGHT` or `PORTRAIT`.
    pub(crate) fn has_special_type(&self, special_type: &str) -> bool {
        self.values(NS_GCAMERA, "SpecialTypeID").any(|value| {
            value
                .strip_prefix(SPECIAL_TYPE_PREFIX)
                .is_some_and(|rest| rest == special_type)
        })
    }

    /// `exif:UserComment` (a language alternative by the XMP specification)
    /// says `comment`, in any of its languages.
    pub(crate) fn has_user_comment(&self, comment: &str) -> bool {
        self.values(NS_EXIF, "UserComment")
            .any(|value| value == comment)
    }

    pub(crate) fn panorama_projection(&self) -> Option<&str> {
        self.property(NS_GPANO, "ProjectionType")
    }

    /// The title, as Shotwell reads it: `dc:title`, then
    /// `photoshop:Headline`, the first that is not blank.
    pub(crate) fn title(&self) -> Option<&str> {
        [
            self.title.as_deref(),
            self.property(NS_DC, "title"),
            self.property(NS_PHOTOSHOP, "Headline"),
        ]
        .into_iter()
        .flatten()
        .find(|title| !title.trim().is_empty())
    }

    /// Capture time from XMP, for files without the EXIF fields (PNG often):
    /// `exif:DateTimeOriginal`, then `photoshop:DateCreated`, then
    /// `xmp:CreateDate`. Date-only values are rejected rather than read as
    /// midnight.
    pub(crate) fn capture_time(&self) -> Option<CaptureTime> {
        [
            (NS_EXIF, "DateTimeOriginal"),
            (NS_PHOTOSHOP, "DateCreated"),
            (NS_XMP, "CreateDate"),
        ]
        .into_iter()
        .find_map(|(namespace, name)| parse_date_time(self.property(namespace, name)?))
    }

    /// The capture time an XMP sidecar states: `exif:DateTimeOriginal`,
    /// then `photoshop:DateCreated`, the two Glister writes there. Not
    /// `xmp:CreateDate`: in a sidecar it is the digitised date, which
    /// another program may have left beside a corrected original date.
    pub(crate) fn sidecar_capture_time(&self) -> Option<CaptureTime> {
        [(NS_EXIF, "DateTimeOriginal"), (NS_PHOTOSHOP, "DateCreated")]
            .into_iter()
            .find_map(|(namespace, name)| parse_date_time(self.property(namespace, name)?))
    }

    /// The orientation an XMP sidecar states: `tiff:Orientation`, where
    /// Glister writes how a photo rotated in it is shown.
    pub(crate) fn sidecar_orientation(&self) -> Option<Orientation> {
        let value = self.property(NS_TIFF, "Orientation")?.trim().parse().ok()?;
        Orientation::from_exif(value)
    }

    /// The position an XMP sidecar states, as latitude and longitude in
    /// decimal degrees: `exif:GPSLatitude` and `exif:GPSLongitude`, where
    /// Glister writes a place set by hand. Both, or none.
    pub(crate) fn sidecar_position(&self) -> Option<(f64, f64)> {
        let latitude = parse_gps_coordinate(self.property(NS_EXIF, "GPSLatitude")?, 'N', 'S')?;
        let longitude = parse_gps_coordinate(self.property(NS_EXIF, "GPSLongitude")?, 'E', 'W')?;
        ((-90.0..=90.0).contains(&latitude) && (-180.0..=180.0).contains(&longitude))
            .then_some((latitude, longitude))
    }

    /// The title an XMP sidecar states: `dc:title`, the one Glister writes
    /// there, as written: on several lines, or with surrounding white
    /// space, if so. A blank one is none.
    pub(crate) fn sidecar_title(&self) -> Option<&str> {
        self.title
            .as_deref()
            .filter(|title| !title.trim().is_empty())
    }

    /// The description an XMP sidecar states, `dc:description`, where
    /// Glister writes the comment, as written. A blank one is none.
    pub(crate) fn sidecar_description(&self) -> Option<&str> {
        self.description
            .as_deref()
            .filter(|description| !description.trim().is_empty())
    }

    /// The edits an XMP sidecar states under Glister's namespace, as the
    /// text the library keeps (`Edits::to_text`): `glister:Straighten` in
    /// degrees, `glister:Crop` (`left top right bottom`),
    /// `glister:RedEyes` (`x,y,radius` separated by spaces) and the colour
    /// sliders. A value that does not read is left out, and one out of
    /// its range brought back in; `None` when no edit is left.
    pub(crate) fn sidecar_edits(&self) -> Option<String> {
        let value = |name| self.property(NS_GLISTER, name);
        let integers = |text: &str, separator: char| -> Option<Vec<i32>> {
            text.split(separator)
                .map(|number| number.trim().parse().ok())
                .collect()
        };
        let mut edits = Edits {
            straighten_degrees: value("Straighten").and_then(|text| text.trim().parse().ok()),
            crop: value("Crop").and_then(|text| match integers(text.trim(), ' ')?.as_slice() {
                [left, top, right, bottom] => Some(CropBox::new(*left, *top, *right, *bottom)),
                _ => None,
            }),
            ..Edits::default()
        };
        if let Some(text) = value("RedEyes") {
            edits.red_eyes = text
                .split_ascii_whitespace()
                .filter_map(|eye| match integers(eye, ',')?.as_slice() {
                    [center_x, center_y, radius] => Some(RedEye {
                        center_x: *center_x,
                        center_y: *center_y,
                        radius: *radius,
                    }),
                    _ => None,
                })
                .collect();
        }
        let mut adjustments = Adjustments::default();
        let mut adjusted = false;
        for (name, slider) in [
            ("Exposure", &mut adjustments.exposure),
            ("Contrast", &mut adjustments.contrast),
            ("Highlights", &mut adjustments.highlights),
            ("Shadows", &mut adjustments.shadows),
            ("Temperature", &mut adjustments.temperature),
            ("Tint", &mut adjustments.tint),
            ("Saturation", &mut adjustments.saturation),
        ] {
            if let Some(number) = value(name).and_then(|text| text.trim().parse().ok()) {
                *slider = number;
                adjusted = true;
            }
        }
        for (name, point) in [
            ("BlackPoint", &mut adjustments.black_point),
            ("WhitePoint", &mut adjustments.white_point),
        ] {
            if let Some(number) = value(name).and_then(|text| text.trim().parse().ok()) {
                *point = number;
                adjusted = true;
            }
        }
        edits.adjustments = adjusted.then_some(adjustments);
        Some(edits.to_text()).filter(|text| !text.is_empty())
    }
}

/// A language alternative (XMP part 1, 8.2.2.4): its `x-default` entry,
/// else its first.
fn language_alternative(node: roxmltree::Node<'_, '_>) -> Option<String> {
    let entries: Vec<_> = node
        .descendants()
        .filter(|entry| {
            entry.tag_name().namespace() == Some(NS_RDF) && entry.tag_name().name() == "li"
        })
        .collect();
    entries
        .iter()
        .find(|entry| entry.attribute((NS_XML, "lang")) == Some("x-default"))
        .or(entries.first())
        .and_then(|entry| entry.text())
        .map(str::to_owned)
}

/// `Item:*` values may be attributes of `Container:Item` or child elements.
fn container_item(node: roxmltree::Node<'_, '_>) -> ContainerItem {
    let mut item = ContainerItem::default();
    let mut set = |name: &str, value: &str| match name {
        "Semantic" => item.semantic = value.trim().to_owned(),
        "Mime" => item.mime = value.trim().to_owned(),
        "Length" => item.length = value.trim().parse().unwrap_or(0),
        "Padding" => item.padding = value.trim().parse().unwrap_or(0),
        _ => {}
    };
    for descendant in node.descendants().filter(roxmltree::Node::is_element) {
        for attribute in descendant.attributes() {
            if attribute.namespace() == Some(NS_ITEM) {
                set(attribute.name(), attribute.value());
            }
        }
        if descendant.tag_name().namespace() == Some(NS_ITEM)
            && let Some(text) = descendant.text()
        {
            set(descendant.tag_name().name(), text);
        }
    }
    item
}

/// An XMP `GPSCoordinate` in decimal degrees: `48,51.5022N` (degrees and
/// decimal minutes) or `48,51,30N` (degrees, minutes and seconds), ending
/// with `positive` or `negative`, the hemisphere.
fn parse_gps_coordinate(text: &str, positive: char, negative: char) -> Option<f64> {
    let text = text.trim();
    let hemisphere = text.chars().next_back()?;
    let sign = if hemisphere == positive {
        1.0
    } else if hemisphere == negative {
        -1.0
    } else {
        return None;
    };
    let numbers: Vec<f64> = text[..text.len() - hemisphere.len_utf8()]
        .split(',')
        .map(|number| {
            let value: f64 = number.trim().parse().ok()?;
            (value.is_finite() && value >= 0.0).then_some(value)
        })
        .collect::<Option<_>>()?;
    let (degrees, minutes, seconds) = match numbers[..] {
        [degrees, minutes] => (degrees, minutes, 0.0),
        [degrees, minutes, seconds] => (degrees, minutes, seconds),
        _ => return None,
    };
    if minutes >= 60.0 || seconds >= 60.0 {
        return None;
    }
    Some(sign * (degrees + minutes / 60.0 + seconds / 3600.0))
}

/// ISO 8601 as XMP uses it: `YYYY-MM-DDThh:mm[:ss[.s+]][Z|±hh:mm]`.
pub(crate) fn parse_date_time(text: &str) -> Option<CaptureTime> {
    let text = text.trim();
    let number = |range: std::ops::Range<usize>| -> Option<u32> {
        let digits = text.get(range)?;
        digits
            .bytes()
            .all(|byte| byte.is_ascii_digit())
            .then(|| digits.parse().ok())?
    };
    let separators_ok = text.get(4..5) == Some("-")
        && text.get(7..8) == Some("-")
        && text.get(10..11) == Some("T")
        && text.get(13..14) == Some(":");
    if !separators_ok {
        return None;
    }
    let mut time = CaptureTime {
        year: number(0..4)? as u16,
        month: number(5..7)? as u8,
        day: number(8..10)? as u8,
        hour: number(11..13)? as u8,
        minute: number(14..16)? as u8,
        second: 0,
        nanosecond: 0,
        utc_offset_minutes: None,
    };
    let mut rest = &text[16..];
    if let Some(seconds) = rest.strip_prefix(':') {
        let digits = seconds.get(0..2)?;
        if !digits.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        time.second = digits.parse().ok()?;
        rest = &seconds[2..];
        if let Some(fraction) = rest.strip_prefix('.') {
            let length = fraction.bytes().take_while(u8::is_ascii_digit).count();
            if length == 0 {
                return None;
            }
            let digits = &fraction[..length.min(9)];
            let scale = 10_u32.pow(9 - digits.len() as u32);
            time.nanosecond = digits.parse::<u32>().ok()? * scale;
            rest = &fraction[length..];
        }
    }
    time.utc_offset_minutes = match rest {
        "" => None,
        "Z" => Some(0),
        _ => {
            let sign = match rest.get(0..1)? {
                "+" => 1,
                "-" => -1,
                _ => return None,
            };
            if rest.len() != 6 || rest.get(3..4) != Some(":") {
                return None;
            }
            let hours: i16 = rest.get(1..3)?.parse().ok()?;
            let minutes: i16 = rest.get(4..6)?.parse().ok()?;
            Some(sign * (hours * 60 + minutes))
        }
    };
    time.validated()
}
