// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Exported copies: an original rendered again as a new baseline JPEG, at
//! most a given long edge, carrying only the metadata it is given.
//!
//! # Pixels
//!
//! [`decode_copy`] decodes as the thumbnails do: a JPEG through the
//! in-process fast path (reduced DCT scale) when it is resized and the
//! path accepts it, anything else in a glycin sandbox. The pixels come out
//! oriented for display, converted to sRGB from the original's ICC profile,
//! transparency flattened onto the thumbnails' neutral grey, and resampled
//! with Lanczos 3. Never upscaled.
//!
//! The copy embeds no ICC profile: both decoders already convert to sRGB,
//! and an untagged JPEG is read as sRGB everywhere (browsers, GNOME). A
//! wide-gamut original therefore loses the colours outside sRGB, as with
//! the "sRGB" export most photo applications default to.
//!
//! # Metadata
//!
//! [`encode_copy`] builds the copy's metadata field by field from a
//! [`CopyMetadata`]; nothing is copied from the original. A copy therefore
//! holds exactly the fields below and nothing else: no maker notes, serial
//! numbers, embedded thumbnail, IPTC, other XMP, ICC profile, MPF index,
//! gain map or Motion Photo video.
//!
//! - EXIF IFD0: `Orientation` (always 1: the pixels are upright), `Make`,
//!   `Model`.
//! - EXIF sub-IFD: `ExifVersion` (0232), `ColorSpace` (sRGB),
//!   `PixelXDimension`, `PixelYDimension`, `DateTimeOriginal`,
//!   `SubSecTimeOriginal`, `OffsetTimeOriginal`, `ExposureTime`,
//!   `FNumber`, `PhotographicSensitivity`, `FocalLength`,
//!   `FocalLengthIn35mmFilm`, `LensModel`, `UserComment`.
//! - GPS IFD, only for [`CopyMetadata::gps`]: `GPSVersionID`,
//!   `GPSLatitudeRef`, `GPSLatitude`, `GPSLongitudeRef`, `GPSLongitude`,
//!   and `GPSAltitudeRef`, `GPSAltitude` when the altitude is known.
//! - XMP, only for a title or keywords: `dc:title`, `dc:subject` (the
//!   keywords) and `lr:hierarchicalSubject` (their paths).
//!
//! Each optional field is written only when known. Without metadata
//! (`None`), the copy holds the encoder's JFIF header and the pixels only.
//!
//! Videos are copied by [`video`].

use std::io::Cursor;
use std::path::Path;

use exif::{Context, Field, In, Rational, Tag, Value};
use jpeg_encoder::{ColorType, Encoder};

use crate::metadata::xmp::{NS_DC, NS_LIGHTROOM};
use crate::metadata::{CaptureTime, GpsPosition};
use crate::thumbnail::{Fit, Thumbnail, ThumbnailError, decode_original};

pub mod video;

/// The start of the name of a copy being written in the folder it goes
/// to. A crash can leave one, hidden, there.
pub const TEMPORARY_PREFIX: &str = ".glister-export-";

/// The JPEG quality copies get unless the user chooses another.
pub const DEFAULT_QUALITY: u8 = 90;

/// What an exported copy states about itself: every field is optional,
/// and written only when given.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CopyMetadata {
    pub captured: Option<CaptureTime>,
    pub camera_make: Option<String>,
    pub camera_model: Option<String>,
    pub lens: Option<String>,
    pub f_number: Option<f64>,
    /// In seconds.
    pub exposure_time: Option<f64>,
    pub iso: Option<u32>,
    pub focal_length_mm: Option<f64>,
    pub focal_length_35mm: Option<u16>,
    /// The only field that locates the picture.
    pub gps: Option<GpsPosition>,
    pub title: Option<String>,
    pub comment: Option<String>,
    /// The picture's tags' names, for `dc:subject`.
    pub keywords: Vec<String>,
    /// The paths of its tags from the top, levels joined by `|`, for
    /// `lr:hierarchicalSubject`.
    pub keyword_paths: Vec<String>,
}

#[derive(Debug)]
pub enum EncodeError {
    /// JPEG sides are 65,535 pixels at most.
    TooLarge {
        width: u32,
        height: u32,
    },
    Encoder(String),
}

impl std::fmt::Display for EncodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TooLarge { width, height } => write!(
                f,
                "{width} × {height} pixels is too large for a JPEG (65,535 at most a side)"
            ),
            Self::Encoder(message) => write!(f, "cannot encode the JPEG: {message}"),
        }
    }
}

impl std::error::Error for EncodeError {}

fn encoder_error(error: impl std::fmt::Display) -> EncodeError {
    EncodeError::Encoder(error.to_string())
}

/// Decodes the original at `path` for a copy whose long edge is at most
/// `long_edge` pixels, or at full size for `None`: oriented, in sRGB.
pub fn decode_copy(
    path: &Path,
    cancellable: &gio::Cancellable,
    long_edge: Option<u32>,
) -> Result<Thumbnail, ThumbnailError> {
    decode_original(path, cancellable, long_edge.map(Fit::LongEdge))
}

/// Encodes `image` as a baseline JPEG at `quality` (1 to 100), with
/// `metadata` (see the module documentation), or with none at all. 4:2:0
/// chroma below quality 90, 4:4:4 from 90 up, as the encoder chooses.
pub fn encode_copy(
    image: &Thumbnail,
    quality: u8,
    metadata: Option<&CopyMetadata>,
) -> Result<Vec<u8>, EncodeError> {
    let too_large = || EncodeError::TooLarge {
        width: image.width,
        height: image.height,
    };
    let width = u16::try_from(image.width).map_err(|_| too_large())?;
    let height = u16::try_from(image.height).map_err(|_| too_large())?;
    let mut out = Vec::with_capacity(image.pixels.len() / 4);
    let mut encoder = Encoder::new(&mut out, quality.clamp(1, 100));
    if let Some(metadata) = metadata {
        encoder
            .add_exif_metadata(&exif_block(metadata, image.width, image.height)?)
            .map_err(encoder_error)?;
        if let Some(xmp) = xmp_packet(metadata) {
            let packet = [b"http://ns.adobe.com/xap/1.0/\0".as_slice(), xmp.as_bytes()].concat();
            encoder.add_app_segment(1, packet).map_err(encoder_error)?;
        }
    }
    encoder
        .encode(&image.pixels, width, height, ColorType::Rgb)
        .map_err(encoder_error)?;
    Ok(out)
}

/// The EXIF block (a TIFF structure) of a copy of `width × height`.
fn exif_block(metadata: &CopyMetadata, width: u32, height: u32) -> Result<Vec<u8>, EncodeError> {
    let field = |tag, value| Field {
        tag,
        ifd_num: In::PRIMARY,
        value,
    };
    let ascii = |text: &str| Value::Ascii(vec![text.as_bytes().to_vec()]);
    let mut fields = vec![
        field(Tag::Orientation, Value::Short(vec![1])),
        field(Tag::ExifVersion, Value::Undefined(b"0232".to_vec(), 0)),
        // sRGB.
        field(Tag::ColorSpace, Value::Short(vec![1])),
        field(Tag::PixelXDimension, Value::Long(vec![width])),
        field(Tag::PixelYDimension, Value::Long(vec![height])),
    ];
    for (tag, text) in [
        (Tag::Make, &metadata.camera_make),
        (Tag::Model, &metadata.camera_model),
        (Tag::LensModel, &metadata.lens),
    ] {
        if let Some(text) = text {
            fields.push(field(tag, ascii(text)));
        }
    }
    if let Some(comment) = &metadata.comment {
        fields.push(field(Tag::UserComment, user_comment(comment)));
    }
    if let Some(time) = metadata.captured {
        fields.push(field(Tag::DateTimeOriginal, ascii(&exif_date_time(time))));
        if time.nanosecond > 0 {
            let millis = format!("{:03}", time.nanosecond / 1_000_000);
            fields.push(field(Tag::SubSecTimeOriginal, ascii(&millis)));
        }
        if let Some(offset) = time.utc_offset_minutes {
            fields.push(field(Tag::OffsetTimeOriginal, ascii(&offset_text(offset))));
        }
    }
    if let Some(seconds) = metadata.exposure_time.filter(|seconds| *seconds > 0.0) {
        fields.push(field(Tag::ExposureTime, exposure_time(seconds)));
    }
    if let Some(f_number) = metadata.f_number {
        fields.push(field(Tag::FNumber, hundredths(f_number)));
    }
    if let Some(iso) = metadata.iso {
        fields.push(field(
            Tag::PhotographicSensitivity,
            Value::Short(vec![u16::try_from(iso).unwrap_or(u16::MAX)]),
        ));
    }
    if let Some(focal) = metadata.focal_length_mm {
        fields.push(field(Tag::FocalLength, hundredths(focal)));
    }
    if let Some(focal) = metadata.focal_length_35mm {
        fields.push(field(Tag::FocalLengthIn35mmFilm, Value::Short(vec![focal])));
    }
    if let Some(gps) = metadata.gps {
        fields.extend(
            gps_fields(gps)
                .into_iter()
                .map(|(tag, value)| field(tag, value)),
        );
    }

    let mut writer = exif::experimental::Writer::new();
    for field in &fields {
        writer.push_field(field);
    }
    let mut out = Cursor::new(Vec::new());
    writer.write(&mut out, false).map_err(encoder_error)?;
    Ok(out.into_inner())
}

/// The GPS IFD's fields for `gps`.
pub(crate) fn gps_fields(gps: GpsPosition) -> Vec<(Tag, Value)> {
    let ascii = |text: &str| Value::Ascii(vec![text.as_bytes().to_vec()]);
    let reference = |positive: bool, yes: &str, no: &str| ascii(if positive { yes } else { no });
    let mut fields = vec![
        (Tag::GPSVersionID, Value::Byte(vec![2, 3, 0, 0])),
        (
            Tag::GPSLatitudeRef,
            reference(gps.latitude >= 0.0, "N", "S"),
        ),
        (Tag::GPSLatitude, dms(gps.latitude.abs())),
        (
            Tag::GPSLongitudeRef,
            reference(gps.longitude >= 0.0, "E", "W"),
        ),
        (Tag::GPSLongitude, dms(gps.longitude.abs())),
    ];
    if let Some(altitude) = gps.altitude_m {
        fields.push((
            Tag::GPSAltitudeRef,
            Value::Byte(vec![u8::from(altitude < 0.0)]),
        ));
        fields.push((Tag::GPSAltitude, hundredths(altitude.abs())));
    }
    debug_assert!(fields.iter().all(|(tag, _)| tag.context() == Context::Gps));
    fields
}

/// A positive number to the hundredth, as one rational.
pub(crate) fn hundredths(number: f64) -> Value {
    Value::Rational(vec![Rational {
        num: (number * 100.0).round() as u32,
        denom: 100,
    }])
}

/// An exposure time as cameras write it: `1/640` below a second when that
/// is within 1 % of it, else in tenths of a second, or in microseconds for
/// the shortest odd times.
fn exposure_time(seconds: f64) -> Value {
    let rational = if seconds < 1.0 {
        let denominator = (1.0 / seconds).round();
        if denominator >= 1.0 && ((1.0 / denominator - seconds) / seconds).abs() <= 0.01 {
            Rational {
                num: 1,
                denom: denominator as u32,
            }
        } else {
            Rational {
                num: (seconds * 1_000_000.0).round() as u32,
                denom: 1_000_000,
            }
        }
    } else {
        Rational {
            num: (seconds * 10.0).round() as u32,
            denom: 10,
        }
    };
    Value::Rational(vec![rational])
}

/// EXIF `UserComment`: ASCII when it can be, else UCS-2, big-endian as
/// the TIFF structures written here are.
pub(crate) fn user_comment(text: &str) -> Value {
    let bytes = if text.is_ascii() {
        [b"ASCII\0\0\0".as_slice(), text.as_bytes()].concat()
    } else {
        let units = text.encode_utf16().flat_map(u16::to_be_bytes);
        b"UNICODE\0".iter().copied().chain(units).collect()
    };
    Value::Undefined(bytes, 0)
}

pub(crate) fn exif_date_time(time: CaptureTime) -> String {
    format!(
        "{:04}:{:02}:{:02} {:02}:{:02}:{:02}",
        time.year, time.month, time.day, time.hour, time.minute, time.second
    )
}

pub(crate) fn offset_text(minutes: i16) -> String {
    let sign = if minutes < 0 { '-' } else { '+' };
    let minutes = minutes.unsigned_abs();
    format!("{sign}{:02}:{:02}", minutes / 60, minutes % 60)
}

/// Degrees, minutes and seconds (to 1/10,000 s), as cameras write them.
pub(crate) fn dms(degrees: f64) -> Value {
    let whole = degrees.trunc();
    let minutes = ((degrees - whole) * 60.0).trunc();
    let seconds = ((degrees - whole) * 60.0 - minutes) * 60.0;
    Value::Rational(vec![
        Rational {
            num: whole as u32,
            denom: 1,
        },
        Rational {
            num: minutes as u32,
            denom: 1,
        },
        Rational {
            num: (seconds * 10_000.0).round() as u32,
            denom: 10_000,
        },
    ])
}

/// The XMP packet of a copy: its title (`dc:title`), its keywords
/// (`dc:subject`) and their paths (`lr:hierarchicalSubject`); `None`
/// without any of them.
fn xmp_packet(metadata: &CopyMetadata) -> Option<String> {
    let mut properties = String::new();
    if let Some(title) = &metadata.title {
        properties.push_str(&format!(
            "<dc:title><rdf:Alt><rdf:li xml:lang=\"x-default\">{}</rdf:li></rdf:Alt></dc:title>",
            xml_text(title)
        ));
    }
    if !metadata.keywords.is_empty() {
        properties.push_str(&format!(
            "<dc:subject>{}</dc:subject>",
            xml_bag(&metadata.keywords)
        ));
    }
    if !metadata.keyword_paths.is_empty() {
        properties.push_str(&format!(
            "<lr:hierarchicalSubject>{}</lr:hierarchicalSubject>",
            xml_bag(&metadata.keyword_paths)
        ));
    }
    if properties.is_empty() {
        return None;
    }
    Some(format!(
        "<?xpacket begin=\"\u{feff}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\n\
         <x:xmpmeta xmlns:x=\"adobe:ns:meta/\">\n\
         <rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\n\
         <rdf:Description rdf:about=\"\" xmlns:dc=\"{NS_DC}\" xmlns:lr=\"{NS_LIGHTROOM}\">\
         {properties}\
         </rdf:Description>\n</rdf:RDF>\n</x:xmpmeta>\n\
         <?xpacket end=\"w\"?>"
    ))
}

/// `values` as an XMP unordered array: an `rdf:Bag` of `rdf:li`.
fn xml_bag(values: &[String]) -> String {
    let items: String = values
        .iter()
        .map(|value| format!("<rdf:li>{}</rdf:li>", xml_text(value)))
        .collect();
    format!("<rdf:Bag>{items}</rdf:Bag>")
}

/// `text` as XML character data. Control characters, which XML 1.0 does
/// not allow, are left out.
pub(crate) fn xml_text(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_control() || matches!(c, '\t' | '\n' | '\r'))
        .collect::<String>()
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

#[cfg(test)]
mod tests;
